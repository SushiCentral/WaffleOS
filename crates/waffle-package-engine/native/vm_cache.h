// SPDX-License-Identifier: Apache-2.0
// Private to the fixed-path QEMU helper. The installed preview never includes it.
#ifndef WAFFLE_VM_UPGRADE
#error "The cached transaction checks are guest-only"
#endif

#include <sys/statvfs.h>

#define VM_SIGNATURE_LIMIT (16U * 1024U)

/* All fixture payloads go to one filesystem. Require room for every
 * addition before writing the journal, without crediting removals. The
 * independent libalpm check still accounts for actual file layout at commit. */
static bool vm_payload_space_available(alpm_handle_t *handle)
{
	struct statvfs space;
	if(statvfs(VM_ROOT_PATH, &space) != 0 || space.f_frsize == 0 ||
		(space.f_flag & ST_RDONLY) != 0) {
		return false;
	}
	uintmax_t remaining = space.f_bavail;
	for(alpm_list_t *node = alpm_trans_get_add(handle); node != NULL; node = node->next) {
		off_t size = alpm_pkg_get_isize(node->data);
		if(size <= 0) {
			return false;
		}
		uintmax_t blocks = 1U + ((uintmax_t)size - 1U) / space.f_frsize;
		if(blocks > remaining) {
			return false;
		}
		remaining -= blocks;
	}
	return true;
}

static bool vm_signature_matches(const char *path, const char *encoded)
{
	if(encoded == NULL || *encoded == '\0' ||
		strnlen(encoded, 2U * VM_SIGNATURE_LIMIT) >= 2U * VM_SIGNATURE_LIMIT) {
		return false;
	}
	unsigned char *expected = NULL;
	size_t length = 0U;
	if(alpm_decode_signature(encoded, &expected, &length) != 0 ||
		expected == NULL || length == 0U || length > VM_SIGNATURE_LIMIT) {
		free(expected);
		return false;
	}
	int fd = open(path, O_RDONLY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK);
	if(fd < 0) {
		free(expected);
		return false;
	}
	struct stat st;
	bool matches = fstat(fd, &st) == 0 && vm_stat_is_secure_root_file(&st) &&
		st.st_size == (off_t)length;
	unsigned char chunk[1024];
	size_t offset = 0U;
	while(matches && offset < length) {
		size_t left = length - offset;
		ssize_t got = read(fd, chunk, left < sizeof(chunk) ? left : sizeof(chunk));
		if(got < 0 && errno == EINTR) {
			continue;
		}
		if(got <= 0 || memcmp(chunk, expected + offset, (size_t)got) != 0) {
			matches = false;
			break;
		}
		offset += (size_t)got;
	}
	if(matches && read(fd, chunk, 1U) != 0) {
		matches = false;
	}
	free(expected);
	return close(fd) == 0 && matches;
}

/* Match the relation fields the resolver uses. The tiny signed fixture
 * preserves their ordering. A change demands new validation, even when the
 * package name, version, signature, digest and sizes still match. */
static bool vm_same_relations(const alpm_list_t *left, const alpm_list_t *right)
{
	size_t count = 0U;
	while(left != NULL && right != NULL) {
		if(++count > MAX_VALUES || left->data == NULL || right->data == NULL) {
			return false;
		}
		char *a = alpm_dep_compute_string(left->data);
		char *b = alpm_dep_compute_string(right->data);
		bool same = a != NULL && b != NULL && *a != '\0' && strcmp(a, b) == 0;
		free(a);
		free(b);
		if(!same) {
			return false;
		}
		left = left->next;
		right = right->next;
	}
	return left == NULL && right == NULL;
}

static bool vm_same_package(alpm_pkg_t *local, alpm_pkg_t *package)
{
	const char *name = alpm_pkg_get_name(local);
	const char *version = alpm_pkg_get_version(local);
	const char *arch = alpm_pkg_get_arch(local);
	return alpm_pkg_get_origin(local) == ALPM_PKG_FROM_FILE &&
		name != NULL && alpm_pkg_get_name(package) != NULL &&
		version != NULL && alpm_pkg_get_version(package) != NULL &&
		arch != NULL && *arch != '\0' && alpm_pkg_get_arch(package) != NULL &&
		strcmp(name, alpm_pkg_get_name(package)) == 0 &&
		strcmp(version, alpm_pkg_get_version(package)) == 0 &&
		strcmp(arch, alpm_pkg_get_arch(package)) == 0 &&
		alpm_pkg_get_size(local) > 0 && alpm_pkg_get_size(local) == alpm_pkg_get_size(package) &&
		alpm_pkg_get_isize(local) > 0 && alpm_pkg_get_isize(local) == alpm_pkg_get_isize(package) &&
		vm_same_relations(alpm_pkg_get_depends(local), alpm_pkg_get_depends(package)) &&
		vm_same_relations(alpm_pkg_get_provides(local), alpm_pkg_get_provides(package)) &&
		vm_same_relations(alpm_pkg_get_replaces(local), alpm_pkg_get_replaces(package)) &&
		vm_same_relations(alpm_pkg_get_conflicts(local), alpm_pkg_get_conflicts(package));
}

static bool vm_cache_matches_transaction_packages(alpm_handle_t *handle)
{
	for(alpm_list_t *node = alpm_trans_get_add(handle); node != NULL; node = node->next) {
		alpm_pkg_t *package = node->data;
		const char *filename = alpm_pkg_get_filename(package);
		const char *expected = alpm_pkg_get_sha256sum(package);
		if(alpm_pkg_get_origin(package) != ALPM_PKG_FROM_SYNCDB ||
			!field_ok(filename, MAX_PACKAGE_FIELD, false) ||
			strchr(filename, '/') != NULL || strcmp(filename, ".") == 0 ||
			strcmp(filename, "..") == 0 || !sha256_field_ok(expected)) {
			return false;
		}
		char path[MAX_PATH_FIELD + MAX_PACKAGE_FIELD + 2U];
		if(!path_join(path, sizeof(path), VM_CACHE_PATH, filename) ||
			!secure_root_file(path)) {
			return false;
		}
		char *actual = alpm_compute_sha256sum(path);
		bool matches = actual != NULL && strcmp(actual, expected) == 0;
		free(actual);
		if(!matches) {
			return false;
		}
		/* Verify the detached signature before creating an in-progress
		 * journal. libalpm also verifies the signed repository package on
		 * commit. A digest alone cannot establish a trusted publisher. */
		char signature[sizeof(path) + 4U];
		int written = snprintf(signature, sizeof(signature), "%s.sig", path);
		alpm_pkg_t *local = NULL;
		if(written < 0 || (size_t)written >= sizeof(signature) ||
			!vm_signature_matches(signature, alpm_pkg_get_base64_sig(package)) ||
			alpm_pkg_load(handle, path, 1, ALPM_SIG_PACKAGE, &local) != 0 || local == NULL) {
			return false;
		}
		bool same = vm_same_package(local, package);
		if(alpm_pkg_free(local) != 0 || !same) {
			return false;
		}
	}
	return true;
}
