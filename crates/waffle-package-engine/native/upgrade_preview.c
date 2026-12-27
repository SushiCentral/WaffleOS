// SPDX-License-Identifier: Apache-2.0
// Read-only pacman sysupgrade planning through libalpm.
#define _GNU_SOURCE
#define _POSIX_C_SOURCE 200809L

#include <alpm.h>

#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <fnmatch.h>
#include <limits.h>
#include <poll.h>
#include <signal.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <sys/utsname.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#if defined(WAFFLE_VM_UPGRADE) && !defined(WAFFLE_PACMAN_CONF)
#error "WAFFLE_VM_UPGRADE requires a fixed WAFFLE_PACMAN_CONF"
#endif

#ifndef WAFFLE_VM_UPGRADE
#ifndef WAFFLE_PACMAN_CONF
#define WAFFLE_PACMAN_CONF "/etc/pacman.conf"
#endif
#endif

#define PACMAN_CONF_BIN "/usr/bin/pacman-conf"
#define MAX_CONFIG_OUTPUT (1024U * 1024U)
#define MAX_REPOSITORIES 128U
#define MAX_VALUES 512U
#define MAX_RECORDS 4096U
#define MAX_OUTPUT (4U * 1024U * 1024U)
#define MAX_REPO_NAME 127U
#define MAX_PACKAGE_FIELD 256U
#define MAX_PATH_FIELD 4095U
#define MAX_APPROVED_INPUT (1024U * 1024U)

#if defined(WAFFLE_VM_UPGRADE)
#define VM_CONFIG_PATH "/var/lib/waffle-upgrade-test/pacman.conf"
#define VM_BASE_PATH "/var/lib/waffle-upgrade-test"
#define VM_ROOT_PATH "/var/lib/waffle-upgrade-test/root"
#define VM_DB_PATH "/var/lib/waffle-upgrade-test/db"
#define VM_GPG_PATH "/var/lib/waffle-upgrade-test/gnupg"
#define VM_CACHE_PATH "/var/lib/waffle-upgrade-test/cache"
#define VM_REPO_PATH "/var/lib/waffle-upgrade-test/repo"
#define VM_REPO_NAME "waffle-fixture"
#define VM_JOURNAL_PATH "/var/lib/waffle-upgrade-test/apply-journal"
#define VM_JOURNAL_TEMP_PATH "/var/lib/waffle-upgrade-test/apply-journal.new"
#define VM_PAUSE_PATH "/var/lib/waffle-upgrade-test/pause-in-commit"
#define VM_CMDLINE_PATH "/proc/cmdline"
#define VM_DMI_VENDOR_PATH "/sys/devices/virtual/dmi/id/sys_vendor"
#define VM_DMI_PRODUCT_PATH "/sys/devices/virtual/dmi/id/product_name"
#define VM_KERNEL_MARKER "waffle.upgrade-test=1"
#define VM_JOURNAL_MAX_BYTES 12U
#define MAX_TRUSTED_TREE_ENTRIES 50000U
#define MAX_TRUSTED_TREE_DEPTH 16U
#endif

enum {
	STATUS_OK = 0,
	STATUS_BUSY = 20,
	STATUS_UNAVAILABLE = 21,
	STATUS_RESOLUTION = 22,
	STATUS_FAILURE = 23,
	STATUS_STALE = 24,
	STATUS_RECOVERY_REQUIRED = 25
};

struct string_list {
	char **items;
	size_t count;
	size_t capacity;
};

struct repository {
	char name[MAX_REPO_NAME + 1U];
	struct string_list servers;
	struct string_list cache_servers;
	struct string_list signature_tokens;
	struct string_list usage_tokens;
	bool signature_seen;
	bool usage_seen;
	int signature_level;
	int usage;
};

struct configuration {
	char root_dir[MAX_PATH_FIELD + 1U];
	char db_path[MAX_PATH_FIELD + 1U];
	char gpg_dir[MAX_PATH_FIELD + 1U];
	struct string_list cache_dirs;
	struct string_list architectures;
	struct string_list ignore_packages;
	struct string_list ignore_groups;
	struct string_list hold_packages;
	struct repository repositories[MAX_REPOSITORIES];
	size_t repository_count;
	int default_signature_level;
	bool root_seen;
	bool db_seen;
	bool gpg_seen;
	bool options_seen;
};

struct replacement {
	char old_name[MAX_PACKAGE_FIELD + 1U];
	char new_name[MAX_PACKAGE_FIELD + 1U];
};

#if defined(WAFFLE_VM_UPGRADE)
struct vm_progress_stream {
	int fd;
	long pipe_buf;
	bool enabled;
};

enum vm_pause_mode {
	VM_PAUSE_NONE,
	VM_PAUSE_STOP,
	VM_PAUSE_WAIT
};
#endif

struct callbacks {
	struct replacement replacements[MAX_RECORDS];
	size_t replacement_count;
	bool required_choice;
	bool callback_failure;
	bool network_attempted;
#if defined(WAFFLE_VM_UPGRADE)
	struct vm_progress_stream *progress;
	enum vm_pause_mode pause_mode;
	bool paused_for_test;
	bool applying_reported;
#endif
};

struct output_plan {
	char **records;
	size_t count;
	size_t capacity;
	size_t bytes;
};

static void free_string_list(struct string_list *list)
{
	for(size_t i = 0; i < list->count; ++i) {
		free(list->items[i]);
	}
	free(list->items);
	list->items = NULL;
	list->count = 0;
	list->capacity = 0;
}

static void free_configuration(struct configuration *config)
{
	free_string_list(&config->cache_dirs);
	free_string_list(&config->architectures);
	free_string_list(&config->ignore_packages);
	free_string_list(&config->ignore_groups);
	free_string_list(&config->hold_packages);
	for(size_t i = 0; i < config->repository_count; ++i) {
		free_string_list(&config->repositories[i].servers);
		free_string_list(&config->repositories[i].cache_servers);
		free_string_list(&config->repositories[i].signature_tokens);
		free_string_list(&config->repositories[i].usage_tokens);
	}
}

static bool push_string(struct string_list *list, const char *value)
{
	if(list->count >= MAX_VALUES) {
		return false;
	}
	if(list->count == list->capacity) {
		size_t next = list->capacity == 0U ? 8U : list->capacity * 2U;
		if(next > MAX_VALUES) {
			next = MAX_VALUES;
		}
		char **items = realloc(list->items, next * sizeof(*items));
		if(items == NULL) {
			return false;
		}
		list->items = items;
		list->capacity = next;
	}
	char *copy = strdup(value);
	if(copy == NULL) {
		return false;
	}
	list->items[list->count++] = copy;
	return true;
}

static bool set_path(char *target, size_t target_size, const char *value)
{
	size_t length = strlen(value);
	if(length == 0U || length >= target_size || value[0] != '/') {
		return false;
	}
	for(size_t i = 0; i < length; ++i) {
		unsigned char c = (unsigned char)value[i];
		if(c < 0x20U || c == 0x7fU || c == '\t') {
			return false;
		}
	}
	memcpy(target, value, length + 1U);
	return true;
}

static char *trim(char *text)
{
	while(*text == ' ' || *text == '\t' || *text == '\r') {
		++text;
	}
	size_t length = strlen(text);
	while(length != 0U && (text[length - 1U] == ' ' || text[length - 1U] == '\t' ||
						text[length - 1U] == '\r')) {
		text[--length] = '\0';
	}
	return text;
}

static bool add_words(struct string_list *list, const char *value)
{
	char *copy = strdup(value);
	if(copy == NULL) {
		return false;
	}
	char *save = NULL;
	for(char *word = strtok_r(copy, " \t", &save); word != NULL;
		word = strtok_r(NULL, " \t", &save)) {
		if(!push_string(list, word)) {
			free(copy);
			return false;
		}
	}
	free(copy);
	return true;
}

static bool valid_repo_name(const char *name)
{
	size_t length = strlen(name);
	if(length == 0U || length > MAX_REPO_NAME || strcmp(name, "local") == 0) {
		return false;
	}
	for(size_t i = 0; i < length; ++i) {
		unsigned char c = (unsigned char)name[i];
		if(!((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') ||
			 (c >= '0' && c <= '9') || c == '-' || c == '_' || c == '.' || c == '+')) {
			return false;
		}
	}
	return true;
}

static struct repository *find_or_add_repository(struct configuration *config,
		const char *name)
{
	if(!valid_repo_name(name)) {
		return NULL;
	}
	for(size_t i = 0; i < config->repository_count; ++i) {
		if(strcmp(config->repositories[i].name, name) == 0) {
			return &config->repositories[i];
		}
	}
	if(config->repository_count >= MAX_REPOSITORIES) {
		return NULL;
	}
	struct repository *repo = &config->repositories[config->repository_count++];
	memset(repo, 0, sizeof(*repo));
	memcpy(repo->name, name, strlen(name) + 1U);
	return repo;
}

static bool set_sig_level(int *level, const char *token)
{
	const int package_bits = ALPM_SIG_PACKAGE | ALPM_SIG_PACKAGE_OPTIONAL |
		ALPM_SIG_PACKAGE_UNKNOWN_OK;
	const int database_bits = ALPM_SIG_DATABASE | ALPM_SIG_DATABASE_OPTIONAL |
		ALPM_SIG_DATABASE_MARGINAL_OK | ALPM_SIG_DATABASE_UNKNOWN_OK;
	const int trust_bits = ALPM_SIG_PACKAGE_UNKNOWN_OK | ALPM_SIG_DATABASE_MARGINAL_OK |
		ALPM_SIG_DATABASE_UNKNOWN_OK;
	if(strcmp(token, "Never") == 0) {
		*level &= ~(package_bits | database_bits);
	} else if(strcmp(token, "Optional") == 0) {
		*level |= ALPM_SIG_PACKAGE | ALPM_SIG_PACKAGE_OPTIONAL |
			ALPM_SIG_DATABASE | ALPM_SIG_DATABASE_OPTIONAL;
	} else if(strcmp(token, "Required") == 0) {
		*level &= ~(ALPM_SIG_PACKAGE_OPTIONAL | ALPM_SIG_DATABASE_OPTIONAL);
		*level |= ALPM_SIG_PACKAGE | ALPM_SIG_DATABASE;
	} else if(strcmp(token, "TrustedOnly") == 0) {
		*level &= ~trust_bits;
	} else if(strcmp(token, "TrustAll") == 0) {
		*level |= ALPM_SIG_PACKAGE_UNKNOWN_OK | ALPM_SIG_DATABASE_MARGINAL_OK |
			ALPM_SIG_DATABASE_UNKNOWN_OK;
	} else if(strcmp(token, "PackageNever") == 0) {
		*level &= ~package_bits;
	} else if(strcmp(token, "PackageOptional") == 0) {
		*level |= ALPM_SIG_PACKAGE | ALPM_SIG_PACKAGE_OPTIONAL;
	} else if(strcmp(token, "PackageRequired") == 0) {
		*level &= ~ALPM_SIG_PACKAGE_OPTIONAL;
		*level |= ALPM_SIG_PACKAGE;
	} else if(strcmp(token, "PackageTrustedOnly") == 0) {
		*level &= ~ALPM_SIG_PACKAGE_UNKNOWN_OK;
	} else if(strcmp(token, "PackageTrustAll") == 0) {
		*level |= ALPM_SIG_PACKAGE_UNKNOWN_OK;
	} else if(strcmp(token, "DatabaseNever") == 0) {
		*level &= ~database_bits;
	} else if(strcmp(token, "DatabaseOptional") == 0) {
		*level |= ALPM_SIG_DATABASE | ALPM_SIG_DATABASE_OPTIONAL;
	} else if(strcmp(token, "DatabaseRequired") == 0) {
		*level &= ~ALPM_SIG_DATABASE_OPTIONAL;
		*level |= ALPM_SIG_DATABASE;
	} else if(strcmp(token, "DatabaseTrustedOnly") == 0) {
		*level &= ~(ALPM_SIG_DATABASE_MARGINAL_OK | ALPM_SIG_DATABASE_UNKNOWN_OK);
	} else if(strcmp(token, "DatabaseTrustAll") == 0) {
		*level |= ALPM_SIG_DATABASE_MARGINAL_OK | ALPM_SIG_DATABASE_UNKNOWN_OK;
	} else {
		return false;
	}
	return true;
}

static bool apply_sig_tokens(int *level, const struct string_list *tokens)
{
	for(size_t i = 0; i < tokens->count; ++i) {
		if(!set_sig_level(level, tokens->items[i])) {
			return false;
		}
	}
	return true;
}

static bool add_option_value(struct configuration *config, const char *key,
		const char *value, bool capture_cache_dirs)
{
	if(strcmp(key, "RootDir") == 0) {
		config->root_seen = true;
		return set_path(config->root_dir, sizeof(config->root_dir), value);
	}
	if(strcmp(key, "DBPath") == 0) {
		config->db_seen = true;
		return set_path(config->db_path, sizeof(config->db_path), value);
	}
	if(strcmp(key, "GPGDir") == 0) {
		config->gpg_seen = true;
		return set_path(config->gpg_dir, sizeof(config->gpg_dir), value);
	}
	if(strcmp(key, "CacheDir") == 0) {
		return !capture_cache_dirs || add_words(&config->cache_dirs, value);
	}
	if(strcmp(key, "Architecture") == 0) {
		return add_words(&config->architectures, value);
	}
	if(strcmp(key, "IgnorePkg") == 0) {
		return add_words(&config->ignore_packages, value);
	}
	if(strcmp(key, "IgnoreGroup") == 0) {
		return add_words(&config->ignore_groups, value);
	}
	if(strcmp(key, "HoldPkg") == 0) {
		return add_words(&config->hold_packages, value);
	}
	if(strcmp(key, "SigLevel") == 0) {
		struct string_list tokens = {0};
		bool ok = add_words(&tokens, value) && apply_sig_tokens(
			&config->default_signature_level, &tokens);
		free_string_list(&tokens);
		return ok;
	}
	if(strcmp(key, "LocalFileSigLevel") == 0 ||
		strcmp(key, "RemoteFileSigLevel") == 0) {
		struct string_list tokens = {0};
		int ignored_level = config->default_signature_level;
		bool ok = add_words(&tokens, value) && apply_sig_tokens(&ignored_level, &tokens);
		free_string_list(&tokens);
		return ok;
	}
	// These options affect downloads, package extraction/commit, logging or display;
	// this helper only reads installed and sync-database metadata and never commits.
	static const char *const metadata_irrelevant[] = {
		"CacheDir", "HookDir", "LogFile", "NoUpgrade", "NoExtract", "CleanMethod",
		"UseSyslog", "Color", "NoProgressBar", "CheckSpace", "VerbosePkgLists",
		"DisableDownloadTimeout", "ParallelDownloads", "DownloadUser", "XferCommand",
		"DisableSandbox", "DisableSandboxFilesystem", "DisableSandboxSyscalls",
		"SandboxUser", "UseDelta", "ILoveCandy", "TotalDownload"
	};
	for(size_t i = 0; i < sizeof(metadata_irrelevant) / sizeof(metadata_irrelevant[0]); ++i) {
		if(strcmp(key, metadata_irrelevant[i]) == 0) {
			return true;
		}
	}
	return false;
}

static bool add_repository_value(struct configuration *config, const char *section,
		const char *key, const char *value)
{
	struct repository *repo = find_or_add_repository(config, section);
	if(repo == NULL) {
		return false;
	}
	if(strcmp(key, "Server") == 0) {
		return add_words(&repo->servers, value);
	}
	if(strcmp(key, "CacheServer") == 0) {
		return add_words(&repo->cache_servers, value);
	}
	if(strcmp(key, "Usage") == 0) {
		repo->usage_seen = true;
		return add_words(&repo->usage_tokens, value);
	}
	if(strcmp(key, "SigLevel") == 0) {
		if(!repo->signature_seen) {
			repo->signature_level = config->default_signature_level;
			repo->signature_seen = true;
		}
		return add_words(&repo->signature_tokens, value);
	}
	return false;
}

static bool parse_configuration(char *text, struct configuration *config,
		bool capture_cache_dirs)
{
	config->default_signature_level = ALPM_SIG_PACKAGE | ALPM_SIG_DATABASE;
	char *section = NULL;
	char *save = NULL;
	for(char *line = strtok_r(text, "\n", &save); line != NULL;
		line = strtok_r(NULL, "\n", &save)) {
		char *item = trim(line);
		if(*item == '\0' || *item == '#') {
			continue;
		}
		size_t length = strlen(item);
		if(item[0] == '[' && length >= 3U && item[length - 1U] == ']') {
			item[length - 1U] = '\0';
			section = item + 1;
			if(strcmp(section, "options") == 0) {
				config->options_seen = true;
			} else if(find_or_add_repository(config, section) == NULL) {
				return false;
			}
			continue;
		}
		if(section == NULL) {
			return false;
		}
		char *equals = strchr(item, '=');
		char *key = item;
		char *value = "";
		if(equals != NULL) {
			*equals = '\0';
			key = trim(key);
			value = trim(equals + 1);
		}
		if(*key == '\0') {
			return false;
		}
		bool ok = strcmp(section, "options") == 0
			? add_option_value(config, key, value, capture_cache_dirs)
			: add_repository_value(config, section, key, value);
		if(!ok) {
			return false;
		}
	}
	if(!config->options_seen || !config->root_seen || !config->db_seen ||
		!config->gpg_seen) {
		return false;
	}
	for(size_t i = 0; i < config->repository_count; ++i) {
		struct repository *repo = &config->repositories[i];
		if(repo->servers.count == 0U || (repo->usage_seen && repo->usage_tokens.count == 0U)) {
			return false;
		}
		if(repo->usage_tokens.count == 0U) {
			repo->usage = ALPM_DB_USAGE_ALL;
		} else {
			for(size_t n = 0; n < repo->usage_tokens.count; ++n) {
				const char *token = repo->usage_tokens.items[n];
				if(strcmp(token, "All") == 0) {
					repo->usage |= ALPM_DB_USAGE_ALL;
				} else if(strcmp(token, "Sync") == 0) {
					repo->usage |= ALPM_DB_USAGE_SYNC;
				} else if(strcmp(token, "Search") == 0) {
					repo->usage |= ALPM_DB_USAGE_SEARCH;
				} else if(strcmp(token, "Install") == 0) {
					repo->usage |= ALPM_DB_USAGE_INSTALL;
				} else if(strcmp(token, "Upgrade") == 0) {
					repo->usage |= ALPM_DB_USAGE_UPGRADE;
				} else {
					return false;
				}
			}
		}
		if(repo->signature_seen && !apply_sig_tokens(&repo->signature_level,
				&repo->signature_tokens)) {
			return false;
		}
	}
	return true;
}

static bool run_pacman_conf(char **output)
{
	int pipes[2];
	if(pipe(pipes) != 0) {
		return false;
	}
	pid_t child = fork();
	if(child < 0) {
		close(pipes[0]);
		close(pipes[1]);
		return false;
	}
	if(child == 0) {
		(void)dup2(pipes[1], STDOUT_FILENO);
		close(pipes[0]);
		close(pipes[1]);
		int nullfd = open("/dev/null", O_RDWR);
		if(nullfd >= 0) {
			(void)dup2(nullfd, STDIN_FILENO);
			(void)dup2(nullfd, STDERR_FILENO);
			close(nullfd);
		}
		char *const args[] = {
			(char *)PACMAN_CONF_BIN, (char *)"--config", (char *)WAFFLE_PACMAN_CONF,
			(char *)"--verbose", NULL
		};
		char *const env[] = {(char *)"PATH=/usr/bin:/bin", (char *)"LC_ALL=C", NULL};
		execve(PACMAN_CONF_BIN, args, env);
		_exit(127);
	}
	close(pipes[1]);
	char *buffer = malloc(MAX_CONFIG_OUTPUT + 1U);
	if(buffer == NULL) {
		close(pipes[0]);
		(void)kill(child, SIGKILL);
		(void)waitpid(child, NULL, 0);
		return false;
	}
	size_t used = 0U;
	bool ok = true;
	struct timespec start;
	if(clock_gettime(CLOCK_MONOTONIC, &start) != 0) {
		ok = false;
	}
	while(ok) {
		struct timespec now;
		if(clock_gettime(CLOCK_MONOTONIC, &now) != 0) {
			ok = false;
			break;
		}
		long elapsed_ms = (now.tv_sec - start.tv_sec) * 1000L +
			(now.tv_nsec - start.tv_nsec) / 1000000L;
		int remaining = 5000 - (int)elapsed_ms;
		if(remaining <= 0) {
			ok = false;
			break;
		}
		struct pollfd pfd = {.fd = pipes[0], .events = POLLIN | POLLHUP};
		int ready = poll(&pfd, 1U, remaining);
		if(ready < 0 && errno == EINTR) {
			continue;
		}
		if(ready <= 0) {
			ok = false;
			break;
		}
		if(used == MAX_CONFIG_OUTPUT) {
			char extra;
			ssize_t count = read(pipes[0], &extra, 1U);
			if(count != 0) {
				ok = false;
			}
			break;
		}
		ssize_t count = read(pipes[0], buffer + used,
			MAX_CONFIG_OUTPUT - used);
		if(count < 0 && errno == EINTR) {
			continue;
		}
		if(count < 0) {
			ok = false;
			break;
		}
		if(count == 0) {
			break;
		}
		used += (size_t)count;
	}
	close(pipes[0]);
	int child_status = 0;
	if(!ok) {
		(void)kill(child, SIGKILL);
	}
	if(waitpid(child, &child_status, 0) < 0 || !WIFEXITED(child_status) ||
		WEXITSTATUS(child_status) != 0) {
		ok = false;
	}
	if(!ok) {
		free(buffer);
		return false;
	}
	buffer[used] = '\0';
	*output = buffer;
	return true;
}

static bool path_join(char *out, size_t size, const char *base, const char *leaf)
{
	size_t base_length = strlen(base);
	int result = snprintf(out, size, "%s%s%s", base,
		base_length != 0U && base[base_length - 1U] == '/' ? "" : "/", leaf);
	return result >= 0 && (size_t)result < size;
}

static bool check_directory_readonly(const char *path)
{
	struct stat st;
	if(lstat(path, &st) != 0 || !S_ISDIR(st.st_mode) || S_ISLNK(st.st_mode)) {
		return false;
	}
	if(access(path, W_OK) == 0) {
		return false;
	}
	return errno == EACCES || errno == EROFS;
}

static bool check_file_readonly(const char *path)
{
	struct stat st;
	if(lstat(path, &st) != 0 || !S_ISREG(st.st_mode) || S_ISLNK(st.st_mode)) {
		return false;
	}
	if(access(path, W_OK) == 0) {
		return false;
	}
	return errno == EACCES || errno == EROFS;
}

static int check_lock_file(const char *db_path)
{
	char lock_path[MAX_PATH_FIELD + 16U];
	if(!path_join(lock_path, sizeof(lock_path), db_path, "db.lck")) {
		return STATUS_FAILURE;
	}
	struct stat st;
	if(lstat(lock_path, &st) == 0) {
		return STATUS_BUSY;
	}
	return errno == ENOENT ? STATUS_OK : STATUS_FAILURE;
}

static bool check_cache(const struct configuration *config)
{
	char path[MAX_PATH_FIELD + MAX_REPO_NAME + 16U];
	if(!path_join(path, sizeof(path), config->db_path, "local")) {
		return false;
	}
	if(!check_directory_readonly(path)) {
		return false;
	}
	if(!path_join(path, sizeof(path), config->db_path, "local/ALPM_DB_VERSION") ||
		!check_file_readonly(path)) {
		return false;
	}
	if(!path_join(path, sizeof(path), config->db_path, "sync")) {
		return false;
	}
	if(!check_directory_readonly(path)) {
		return false;
	}
	for(size_t i = 0; i < config->repository_count; ++i) {
		const struct repository *repo = &config->repositories[i];
		if((repo->usage & (ALPM_DB_USAGE_INSTALL | ALPM_DB_USAGE_UPGRADE)) == 0) {
			continue;
		}
		char dbname[MAX_REPO_NAME + 4U];
		char sync_dir[MAX_PATH_FIELD + 8U];
		int length = snprintf(dbname, sizeof(dbname), "%s.db", repo->name);
		if(length < 0 || (size_t)length >= sizeof(dbname) ||
			!path_join(sync_dir, sizeof(sync_dir), config->db_path, "sync") ||
			!path_join(path, sizeof(path), sync_dir, dbname)) {
			return false;
		}
		struct stat st;
		if(stat(path, &st) != 0 || !S_ISREG(st.st_mode)) {
			return false;
		}
	}
	return true;
}

static bool field_ok(const char *value, size_t maximum, bool empty_ok)
{
	if(value == NULL) {
		return false;
	}
	size_t length = strlen(value);
	if((length == 0U && !empty_ok) || length > maximum) {
		return false;
	}
	for(size_t i = 0; i < length; ++i) {
		unsigned char c = (unsigned char)value[i];
		if(c < 0x20U || c == 0x7fU || c == '\t') {
			return false;
		}
	}
	return true;
}

static bool copy_field(char *out, size_t capacity, const char *value,
		size_t maximum, bool empty_ok)
{
	if(!field_ok(value, maximum, empty_ok) || strlen(value) >= capacity) {
		return false;
	}
	memcpy(out, value, strlen(value) + 1U);
	return true;
}

static bool sha256_field_ok(const char *value)
{
	if(value == NULL || strlen(value) != 64U) {
		return false;
	}
	for(size_t i = 0; i < 64U; ++i) {
		if(!((value[i] >= '0' && value[i] <= '9') ||
			(value[i] >= 'a' && value[i] <= 'f'))) {
			return false;
		}
	}
	return true;
}

static bool push_record(struct output_plan *plan, const char *format, ...)
{
	if(plan->count >= MAX_RECORDS) {
		return false;
	}
	va_list args;
	va_start(args, format);
	va_list copy;
	va_copy(copy, args);
	int needed = vsnprintf(NULL, 0U, format, copy);
	va_end(copy);
	if(needed < 0 || (size_t)needed + 1U > MAX_OUTPUT - plan->bytes) {
		va_end(args);
		return false;
	}
	char *record = malloc((size_t)needed + 1U);
	if(record == NULL) {
		va_end(args);
		return false;
	}
	(void)vsnprintf(record, (size_t)needed + 1U, format, args);
	va_end(args);
	if(plan->count == plan->capacity) {
		size_t next = plan->capacity == 0U ? 32U : plan->capacity * 2U;
		if(next > MAX_RECORDS) {
			next = MAX_RECORDS;
		}
		char **records = realloc(plan->records, next * sizeof(*records));
		if(records == NULL) {
			free(record);
			return false;
		}
		plan->records = records;
		plan->capacity = next;
	}
	plan->records[plan->count++] = record;
	plan->bytes += (size_t)needed + 1U;
	return true;
}

static void free_plan(struct output_plan *plan)
{
	for(size_t i = 0; i < plan->count; ++i) {
		free(plan->records[i]);
	}
	free(plan->records);
	memset(plan, 0, sizeof(*plan));
}

static int compare_records(const void *left, const void *right)
{
	const char *const *a = left;
	const char *const *b = right;
	return strcmp(*a, *b);
}

static void sort_plan(struct output_plan *plan)
{
	if(plan->count != 0U) {
		qsort(plan->records, plan->count, sizeof(*plan->records), compare_records);
	}
}

static bool plan_within_limit(const struct output_plan *plan, size_t limit)
{
	size_t total = 0U;
	for(size_t i = 0; i < plan->count; ++i) {
		size_t length = strlen(plan->records[i]);
		if(length > limit - total) {
			return false;
		}
		total += length;
	}
	return true;
}

static void discard_log(void *context, alpm_loglevel_t level, const char *format,
		va_list args)
{
	(void)context;
	(void)level;
	(void)format;
	(void)args;
}

#if defined(WAFFLE_VM_UPGRADE)
enum vm_progress_event {
	VM_PROGRESS_COMMIT_STARTED,
	VM_PROGRESS_APPLYING,
	VM_PROGRESS_COMMITTED,
	VM_PROGRESS_RECOVERY_REQUIRED
};

static const char *const vm_progress_records[] = {
	"{\"version\":1,\"event\":\"commit_started\"}\n",
	"{\"version\":1,\"event\":\"applying\"}\n",
	"{\"version\":1,\"event\":\"committed\"}\n",
	"{\"version\":1,\"event\":\"recovery_required\"}\n"
};

static bool vm_progress_stream_open(struct vm_progress_stream *stream)
{
	struct stat stdout_metadata;
	int stdout_flags = fcntl(STDOUT_FILENO, F_GETFL);
	if(stdout_flags < 0 || (stdout_flags & O_ACCMODE) == O_RDONLY ||
		fstat(STDOUT_FILENO, &stdout_metadata) != 0 ||
		!S_ISFIFO(stdout_metadata.st_mode)) {
		return false;
	}
	int fd = open("/proc/self/fd/1", O_WRONLY | O_NONBLOCK | O_CLOEXEC);
	if(fd < 0) {
		return false;
	}
	struct stat progress_metadata;
	int file_flags = fcntl(fd, F_GETFL);
	int descriptor_flags = fcntl(fd, F_GETFD);
	bool same_pipe = fstat(fd, &progress_metadata) == 0 &&
		S_ISFIFO(progress_metadata.st_mode) &&
		progress_metadata.st_dev == stdout_metadata.st_dev &&
		progress_metadata.st_ino == stdout_metadata.st_ino;
	if(!same_pipe || file_flags < 0 || (file_flags & O_ACCMODE) != O_WRONLY ||
		(file_flags & O_NONBLOCK) == 0 || descriptor_flags < 0 ||
		(descriptor_flags & FD_CLOEXEC) == 0) {
		close(fd);
		return false;
	}
	errno = 0;
	long pipe_buf = fpathconf(fd, _PC_PIPE_BUF);
	if(pipe_buf < 0 && errno == 0) {
		pipe_buf = PIPE_BUF;
	}
	if(pipe_buf <= 0) {
		close(fd);
		return false;
	}
	for(size_t i = 0; i < sizeof(vm_progress_records) /
		sizeof(vm_progress_records[0]); ++i) {
		if(strlen(vm_progress_records[i]) >= (size_t)pipe_buf) {
			close(fd);
			return false;
		}
	}
	stream->fd = fd;
	stream->pipe_buf = pipe_buf;
	stream->enabled = true;
	return true;
}

static void vm_progress_stream_close(struct vm_progress_stream *stream)
{
	if(stream->fd >= 0) {
		(void)close(stream->fd);
		stream->fd = -1;
	}
	stream->enabled = false;
}

static void vm_progress_emit(struct vm_progress_stream *stream,
		enum vm_progress_event event)
{
	size_t event_index = (size_t)event;
	if(stream == NULL || !stream->enabled || event_index >=
		sizeof(vm_progress_records) / sizeof(vm_progress_records[0])) {
		return;
	}
	const char *record = vm_progress_records[event_index];
	size_t length = strlen(record);
	if(length >= (size_t)stream->pipe_buf || length >= PIPE_BUF) {
		stream->enabled = false;
		return;
	}
	struct sigaction ignore_action;
	struct sigaction previous_action;
	memset(&ignore_action, 0, sizeof(ignore_action));
	ignore_action.sa_handler = SIG_IGN;
	if(sigemptyset(&ignore_action.sa_mask) != 0 ||
		sigaction(SIGPIPE, &ignore_action, &previous_action) != 0) {
		stream->enabled = false;
		return;
	}
	ssize_t written = write(stream->fd, record, length);
	int write_error = errno;
	bool restored = sigaction(SIGPIPE, &previous_action, NULL) == 0;
	errno = write_error;
	if(!restored || written != (ssize_t)length) {
		// In particular, EPIPE and EAGAIN stop reporting without affecting commit.
		stream->enabled = false;
	}
}
#endif

static void observe_event(void *context, alpm_event_t *event)
{
	struct callbacks *callbacks = context;
	if(event->type == ALPM_EVENT_DB_RETRIEVE_START ||
		event->type == ALPM_EVENT_PKG_RETRIEVE_START ||
		event->type == ALPM_EVENT_KEY_DOWNLOAD_START) {
		callbacks->network_attempted = true;
	}
#if defined(WAFFLE_VM_UPGRADE)
	if(event->type == ALPM_EVENT_PACKAGE_OPERATION_START &&
		callbacks->progress != NULL && !callbacks->applying_reported) {
		callbacks->applying_reported = true;
		vm_progress_emit(callbacks->progress, VM_PROGRESS_APPLYING);
	}
	if(callbacks->pause_mode != VM_PAUSE_NONE && !callbacks->paused_for_test &&
		event->type == ALPM_EVENT_PACKAGE_OPERATION_START) {
		callbacks->paused_for_test = true;
		if(callbacks->pause_mode == VM_PAUSE_WAIT) {
			// Leave sudo's job control idle while the fixture interrupts this child.
			for(;;) {
				(void)pause();
			}
		}
		if(raise(SIGSTOP) != 0) {
			callbacks->callback_failure = true;
		}
	}
#endif
}

static int refuse_fetch(void *context, const char *url, const char *local_path,
		int force)
{
	struct callbacks *callbacks = context;
	(void)url;
	(void)local_path;
	(void)force;
	callbacks->network_attempted = true;
	return -1;
}

static void answer_question(void *context, alpm_question_t *question)
{
	struct callbacks *callbacks = context;
	switch(question->type) {
	case ALPM_QUESTION_REPLACE_PKG: {
		alpm_question_replace_t *replace = &question->replace;
		const char *old_name = alpm_pkg_get_name(replace->oldpkg);
		const char *new_name = alpm_pkg_get_name(replace->newpkg);
		if(callbacks->replacement_count >= MAX_RECORDS ||
			!copy_field(callbacks->replacements[callbacks->replacement_count].old_name,
				sizeof(callbacks->replacements[0].old_name), old_name,
				MAX_PACKAGE_FIELD, false) ||
			!copy_field(callbacks->replacements[callbacks->replacement_count].new_name,
				sizeof(callbacks->replacements[0].new_name), new_name,
				MAX_PACKAGE_FIELD, false)) {
			callbacks->callback_failure = true;
			replace->replace = 0;
			return;
		}
		++callbacks->replacement_count;
		replace->replace = 1;
		break;
	}
	case ALPM_QUESTION_SELECT_PROVIDER:
		callbacks->required_choice = true;
		question->select_provider.use_index = 0;
		break;
	case ALPM_QUESTION_INSTALL_IGNOREPKG:
		callbacks->required_choice = true;
		question->install_ignorepkg.install = 0;
		break;
	case ALPM_QUESTION_CONFLICT_PKG:
		callbacks->required_choice = true;
		question->conflict.remove = 0;
		break;
	case ALPM_QUESTION_CORRUPTED_PKG:
		callbacks->required_choice = true;
		question->corrupted.remove = 0;
		break;
	case ALPM_QUESTION_REMOVE_PKGS:
		callbacks->required_choice = true;
		question->remove_pkgs.skip = 0;
		break;
	case ALPM_QUESTION_IMPORT_KEY:
		callbacks->required_choice = true;
		question->import_key.import = 0;
		break;
	default:
		callbacks->required_choice = true;
		question->any.answer = 0;
		break;
	}
}

static bool validate_paths_and_cache(const struct configuration *config)
{
	char path[MAX_PATH_FIELD + 32U];
	if(!check_directory_readonly(config->root_dir) ||
		!check_directory_readonly(config->db_path) ||
		!check_directory_readonly(config->gpg_dir)) {
		return false;
	}
	if(!path_join(path, sizeof(path), config->db_path, "local") ||
		!check_directory_readonly(path)) {
		return false;
	}
	if(!path_join(path, sizeof(path), config->db_path, "sync") ||
		!check_directory_readonly(path)) {
		return false;
	}
	if(!path_join(path, sizeof(path), config->db_path, "local/ALPM_DB_VERSION") ||
		!check_file_readonly(path)) {
		return false;
	}
	return check_cache(config);
}

static bool install_options(alpm_handle_t *handle,
		const struct configuration *config);
static bool register_repositories(alpm_handle_t *handle,
		const struct configuration *config);
static bool collect_plan(alpm_handle_t *handle, const struct configuration *config,
		const struct callbacks *callbacks, struct output_plan *plan,
		bool include_digests);
static int classify_alpm_error(alpm_handle_t *handle, const char *db_path);
static int classify_owned_alpm_error(alpm_handle_t *handle);

#if defined(WAFFLE_VM_UPGRADE)
static bool secure_root_directory(const char *path)
{
	struct stat st;
	return lstat(path, &st) == 0 && S_ISDIR(st.st_mode) && !S_ISLNK(st.st_mode) &&
		st.st_uid == 0 && (st.st_mode & 0022) == 0;
}

static bool vm_stat_is_secure_root_file(const struct stat *st)
{
	return S_ISREG(st->st_mode) && st->st_uid == 0 && st->st_nlink == 1 &&
		(st->st_mode & 0022) == 0;
}

static bool secure_root_file(const char *path)
{
	struct stat st;
	return lstat(path, &st) == 0 && !S_ISLNK(st.st_mode) &&
		vm_stat_is_secure_root_file(&st);
}

static bool secure_tree_walk(const char *path, size_t depth, size_t *entries)
{
	if(depth > MAX_TRUSTED_TREE_DEPTH || ++(*entries) > MAX_TRUSTED_TREE_ENTRIES) {
		return false;
	}
	struct stat st;
	if(lstat(path, &st) != 0 || S_ISLNK(st.st_mode) || st.st_uid != 0 ||
		(st.st_mode & 0022) != 0) {
		return false;
	}
	if(S_ISREG(st.st_mode)) {
		return st.st_nlink == 1;
	}
	if(!S_ISDIR(st.st_mode)) {
		return false;
	}
	DIR *directory = opendir(path);
	if(directory == NULL) {
		return false;
	}
	bool ok = true;
	while(ok) {
		// A partial directory listing cannot establish ownership of the tree.
		// Recursion and lstat can change errno between directory reads.
		errno = 0;
		struct dirent *entry = readdir(directory);
		if(entry == NULL) {
			ok = errno == 0;
			break;
		}
		if(strcmp(entry->d_name, ".") == 0 || strcmp(entry->d_name, "..") == 0) {
			continue;
		}
		char child[MAX_PATH_FIELD + 1U];
		if(!path_join(child, sizeof(child), path, entry->d_name) ||
			!secure_tree_walk(child, depth + 1U, entries)) {
			ok = false;
		}
	}
	if(closedir(directory) != 0) {
		ok = false;
	}
	return ok;
}

static bool secure_root_tree(const char *path)
{
	size_t entries = 0U;
	return secure_tree_walk(path, 0U, &entries);
}

static bool read_small_file(const char *path, char *buffer, size_t capacity)
{
	if(capacity < 2U) {
		return false;
	}
	int fd = open(path, O_RDONLY | O_CLOEXEC);
	if(fd < 0) {
		return false;
	}
	size_t used = 0U;
	bool ok = true;
	while(used < capacity - 1U) {
		ssize_t count = read(fd, buffer + used, capacity - 1U - used);
		if(count < 0 && errno == EINTR) {
			continue;
		}
		if(count < 0) {
			ok = false;
			break;
		}
		if(count == 0) {
			break;
		}
		used += (size_t)count;
	}
	if(ok && used == capacity - 1U) {
		char extra;
		ssize_t count;
		do {
			count = read(fd, &extra, 1U);
		} while(count < 0 && errno == EINTR);
		if(count != 0) {
			ok = false;
		}
	}
	if(close(fd) != 0) {
		ok = false;
	}
	if(!ok || used == 0U || memchr(buffer, '\0', used) != NULL) {
		return false;
	}
	while(used != 0U && (buffer[used - 1U] == '\n' || buffer[used - 1U] == '\r')) {
		--used;
	}
	buffer[used] = '\0';
	return used != 0U;
}

static bool vm_kernel_marker_present(void)
{
	char command_line[8192];
	if(!read_small_file(VM_CMDLINE_PATH, command_line, sizeof(command_line))) {
		return false;
	}
	char *save = NULL;
	for(char *token = strtok_r(command_line, " \t\r\n", &save); token != NULL;
		token = strtok_r(NULL, " \t\r\n", &save)) {
		if(strcmp(token, VM_KERNEL_MARKER) == 0) {
			return true;
		}
	}
	return false;
}

static bool vm_qemu_dmi_present(void)
{
	char vendor[128];
	char product[256];
	return read_small_file(VM_DMI_VENDOR_PATH, vendor, sizeof(vendor)) &&
		read_small_file(VM_DMI_PRODUCT_PATH, product, sizeof(product)) &&
		strcmp(vendor, "QEMU") == 0 && strncmp(product, "Standard PC", 11U) == 0;
}

static bool vm_config_file_is_fixed_and_trusted(void)
{
	return strcmp(WAFFLE_PACMAN_CONF, VM_CONFIG_PATH) == 0 &&
		secure_root_directory("/var") && secure_root_directory("/var/lib") &&
		secure_root_directory(VM_BASE_PATH) && secure_root_file(VM_CONFIG_PATH);
}

static bool vm_test_environment_is_valid(bool require_root)
{
	if((require_root && (getuid() != 0 || geteuid() != 0)) ||
		!vm_kernel_marker_present() || !vm_qemu_dmi_present() ||
		!vm_config_file_is_fixed_and_trusted()) {
		return false;
	}
	return true;
}

static bool path_matches(const char *actual, const char *expected)
{
	size_t length = strlen(actual);
	while(length > 1U && actual[length - 1U] == '/') {
		--length;
	}
	return strlen(expected) == length && memcmp(actual, expected, length) == 0;
}

static bool vm_configuration_is_fixed(const struct configuration *config)
{
	if(!path_matches(config->root_dir, VM_ROOT_PATH) ||
		!path_matches(config->db_path, VM_DB_PATH) ||
		!path_matches(config->gpg_dir, VM_GPG_PATH) ||
		config->cache_dirs.count != 1U ||
		!path_matches(config->cache_dirs.items[0], VM_CACHE_PATH) ||
		config->repository_count != 1U) {
		return false;
	}
	const struct repository *repo = &config->repositories[0];
	if(strcmp(repo->name, VM_REPO_NAME) != 0 || repo->servers.count != 1U ||
		repo->cache_servers.count != 0U ||
		!(repo->usage & ALPM_DB_USAGE_INSTALL) || !(repo->usage & ALPM_DB_USAGE_UPGRADE) ||
		/* Both the package and its metadata must have a trusted signature.
		 * Exact comparison also rejects optional and unknown-trust flags. */
		config->default_signature_level != (ALPM_SIG_PACKAGE | ALPM_SIG_DATABASE) ||
		(repo->signature_seen && repo->signature_level != config->default_signature_level)) {
		return false;
	}
	const char *server = repo->servers.items[0];
	const char *prefix = "file:///var/lib/waffle-upgrade-test/repo";
	size_t prefix_length = strlen(prefix);
	if(strncmp(server, prefix, prefix_length) != 0 ||
		(server[prefix_length] != '\0' &&
		 !(server[prefix_length] == '/' && server[prefix_length + 1U] == '\0'))) {
		return false;
	}
	char path[MAX_PATH_FIELD + 32U];
	char sync_db[MAX_PATH_FIELD + 64U];
	char local_version[MAX_PATH_FIELD + 64U];
	if(!secure_root_directory(VM_ROOT_PATH) || !secure_root_directory(VM_DB_PATH) ||
		!secure_root_directory(VM_GPG_PATH) || !secure_root_tree(VM_GPG_PATH) ||
		!secure_root_directory(VM_CACHE_PATH) ||
		!secure_root_directory(VM_REPO_PATH) ||
		!secure_root_tree(VM_ROOT_PATH) || !secure_root_tree(VM_DB_PATH) ||
		!secure_root_tree(VM_CACHE_PATH) ||
		!secure_root_tree(VM_REPO_PATH) ||
		!path_join(path, sizeof(path), VM_DB_PATH, "local") ||
		!secure_root_directory(path) ||
		!path_join(path, sizeof(path), VM_DB_PATH, "sync") ||
		!secure_root_directory(path) ||
		!path_join(local_version, sizeof(local_version), VM_DB_PATH,
			"local/ALPM_DB_VERSION") || !secure_root_file(local_version) ||
		!path_join(sync_db, sizeof(sync_db), VM_DB_PATH,
			"sync/waffle-fixture.db") || !secure_root_file(sync_db) ||
		!secure_root_file(VM_DB_PATH "/sync/waffle-fixture.db.sig")) {
		return false;
	}
	return true;
}

static enum vm_pause_mode vm_pause_trigger(void)
{
	char mode[16];
	if(!secure_root_file(VM_PAUSE_PATH) ||
		!read_small_file(VM_PAUSE_PATH, mode, sizeof(mode))) {
		return VM_PAUSE_NONE;
	}
	if(strcmp(mode, "pause") == 0) {
		return VM_PAUSE_STOP;
	}
	return strcmp(mode, "wait") == 0 ? VM_PAUSE_WAIT : VM_PAUSE_NONE;
}

enum vm_journal_state {
	VM_JOURNAL_NONE,
	VM_JOURNAL_COMMITTED,
	VM_JOURNAL_IN_PROGRESS,
	VM_JOURNAL_FAILED,
	VM_JOURNAL_UNCERTAIN
};

struct vm_path_observation {
	bool present;
	struct stat metadata;
};

struct vm_journal_observation {
	struct vm_path_observation temporary;
	struct vm_path_observation journal_file;
	enum vm_journal_state state;
	bool content_trusted;
	bool recoverable;
	size_t content_length;
	char content[VM_JOURNAL_MAX_BYTES + 1U];
};

struct vm_transaction_snapshot {
	struct vm_journal_observation journal;
	struct vm_path_observation lock_file;
	bool lock_trusted;
};

static bool vm_stat_same(const struct stat *left, const struct stat *right)
{
	return left->st_dev == right->st_dev && left->st_ino == right->st_ino &&
		left->st_mode == right->st_mode && left->st_uid == right->st_uid &&
		left->st_gid == right->st_gid && left->st_nlink == right->st_nlink &&
		left->st_size == right->st_size &&
		left->st_mtim.tv_sec == right->st_mtim.tv_sec &&
		left->st_mtim.tv_nsec == right->st_mtim.tv_nsec &&
		left->st_ctim.tv_sec == right->st_ctim.tv_sec &&
		left->st_ctim.tv_nsec == right->st_ctim.tv_nsec;
}

static bool vm_observe_path(const char *path, struct vm_path_observation *observation)
{
	memset(observation, 0, sizeof(*observation));
	if(lstat(path, &observation->metadata) == 0) {
		observation->present = true;
		return true;
	}
	if(errno == ENOENT) {
		return true;
	}
	return false;
}

static enum vm_journal_state vm_classify_journal_content(const char *content,
		size_t length)
{
	if(length == 10U && memcmp(content, "committed\n", 10U) == 0) {
		return VM_JOURNAL_COMMITTED;
	}
	if(length == 12U && memcmp(content, "in-progress\n", 12U) == 0) {
		return VM_JOURNAL_IN_PROGRESS;
	}
	if(length == 7U && memcmp(content, "failed\n", 7U) == 0) {
		return VM_JOURNAL_FAILED;
	}
	return VM_JOURNAL_UNCERTAIN;
}

static bool vm_read_journal_state(struct vm_journal_observation *observation)
{
	observation->state = VM_JOURNAL_UNCERTAIN;
	observation->content_trusted = false;
	observation->content_length = 0U;
	if(!observation->journal_file.present) {
		observation->state = VM_JOURNAL_NONE;
		observation->content_trusted = true;
		return true;
	}
	const struct stat *path_metadata = &observation->journal_file.metadata;
	if(!vm_stat_is_secure_root_file(path_metadata) ||
		path_metadata->st_size < 0 ||
		(uintmax_t)path_metadata->st_size > VM_JOURNAL_MAX_BYTES) {
		return true;
	}
	int fd = open(VM_JOURNAL_PATH,
		O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK);
	if(fd < 0) {
		return true;
	}
	struct stat before_read;
	if(fstat(fd, &before_read) != 0 ||
		!vm_stat_is_secure_root_file(&before_read) ||
		!vm_stat_same(path_metadata, &before_read)) {
		(void)close(fd);
		return true;
	}
	size_t used = 0U;
	bool ok = true;
	while(used < sizeof(observation->content)) {
		ssize_t count = read(fd, observation->content + used,
			sizeof(observation->content) - used);
		if(count < 0 && errno == EINTR) {
			continue;
		}
		if(count < 0) {
			ok = false;
			break;
		}
		if(count == 0) {
			break;
		}
		used += (size_t)count;
	}
	struct stat after_read;
	if(fstat(fd, &after_read) != 0 ||
		!vm_stat_same(&before_read, &after_read)) {
		ok = false;
	}
	if(close(fd) != 0) {
		ok = false;
	}
	if(!ok || used > VM_JOURNAL_MAX_BYTES || memchr(observation->content, '\0', used) != NULL) {
		return true;
	}
	observation->content_length = used;
	observation->content_trusted = true;
	observation->state = vm_classify_journal_content(observation->content, used);
	return true;
}

static bool vm_inspect_journal(struct vm_journal_observation *observation)
{
	memset(observation, 0, sizeof(*observation));
	if(!vm_observe_path(VM_JOURNAL_TEMP_PATH, &observation->temporary) ||
		!vm_observe_path(VM_JOURNAL_PATH, &observation->journal_file) ||
		!vm_read_journal_state(observation)) {
		return false;
	}
	observation->recoverable = !observation->temporary.present &&
		observation->content_trusted &&
		(observation->state == VM_JOURNAL_NONE ||
		 observation->state == VM_JOURNAL_COMMITTED);
	if(observation->temporary.present) {
		observation->state = VM_JOURNAL_UNCERTAIN;
	}
	return true;
}

static bool vm_journal_is_recoverable(void)
{
	struct vm_journal_observation observation;
	return vm_inspect_journal(&observation) && observation.recoverable;
}

static bool vm_capture_transaction_snapshot(struct vm_transaction_snapshot *snapshot)
{
	char lock_path[MAX_PATH_FIELD + 16U];
	memset(snapshot, 0, sizeof(*snapshot));
	if(!vm_inspect_journal(&snapshot->journal) ||
		!path_join(lock_path, sizeof(lock_path), VM_DB_PATH, "db.lck") ||
		!vm_observe_path(lock_path, &snapshot->lock_file)) {
		return false;
	}
	snapshot->lock_trusted = !snapshot->lock_file.present ||
		vm_stat_is_secure_root_file(&snapshot->lock_file.metadata);
	return true;
}

static bool vm_path_observation_same(const struct vm_path_observation *left,
		const struct vm_path_observation *right)
{
	return left->present == right->present &&
		(!left->present || vm_stat_same(&left->metadata, &right->metadata));
}

static bool vm_journal_observation_same(const struct vm_journal_observation *left,
		const struct vm_journal_observation *right)
{
	return vm_path_observation_same(&left->temporary, &right->temporary) &&
		vm_path_observation_same(&left->journal_file, &right->journal_file) &&
		left->state == right->state &&
		left->content_trusted == right->content_trusted &&
		left->recoverable == right->recoverable &&
		left->content_length == right->content_length &&
		memcmp(left->content, right->content, left->content_length) == 0;
}

static const char *vm_journal_state_name(enum vm_journal_state state)
{
	switch(state) {
	case VM_JOURNAL_NONE:
		return "none";
	case VM_JOURNAL_COMMITTED:
		return "committed";
	case VM_JOURNAL_IN_PROGRESS:
		return "in_progress";
	case VM_JOURNAL_FAILED:
		return "failed";
	case VM_JOURNAL_UNCERTAIN:
	default:
		return "uncertain";
	}
}

static int run_transaction_status(void)
{
	if(!secure_root_directory(VM_DB_PATH)) {
		return STATUS_FAILURE;
	}
	struct vm_transaction_snapshot before;
	struct vm_transaction_snapshot after;
	if(!vm_capture_transaction_snapshot(&before) ||
		!vm_capture_transaction_snapshot(&after) ||
		!secure_root_directory(VM_DB_PATH)) {
		return STATUS_FAILURE;
	}
	bool journal_stable = vm_journal_observation_same(&before.journal, &after.journal);
	bool lock_stable = vm_path_observation_same(&before.lock_file, &after.lock_file) &&
		before.lock_trusted == after.lock_trusted;
	bool lock_present = before.lock_file.present || after.lock_file.present;
	enum vm_journal_state journal_state = journal_stable ? before.journal.state :
		VM_JOURNAL_UNCERTAIN;
	const char *status;
	const char *guidance;
	if(!journal_stable || !before.journal.content_trusted ||
		!lock_stable || !before.lock_trusted ||
		journal_state == VM_JOURNAL_UNCERTAIN ||
		journal_state == VM_JOURNAL_IN_PROGRESS ||
		journal_state == VM_JOURNAL_FAILED) {
		status = "recovery_required";
		guidance = "An in-progress journal may be live; observe activity and preserve the journal and lock. Do not unlock or retry blindly.";
	} else if(lock_present) {
		status = "busy";
		guidance = "The lock alone does not prove an active transaction; preserve it and check the journal.";
	} else if(journal_state == VM_JOURNAL_COMMITTED) {
		status = "committed";
		guidance = "The commit is recorded; preserve the journal and check any lock before recovery.";
	} else {
		status = "idle";
		guidance = "No journal or lock was observed; inspect again before acting on a later state.";
	}
	if(printf("{\"status\":\"%s\",\"journal\":\"%s\",\"lock_present\":%s,\"guidance\":\"%s\"}\n",
		status, vm_journal_state_name(journal_state),
		lock_present ? "true" : "false", guidance) < 0 || fflush(stdout) != 0) {
		return STATUS_FAILURE;
	}
	return STATUS_OK;
}

static bool write_journal_state(const char *state)
{
	if(!secure_root_directory(VM_BASE_PATH)) {
		return false;
	}
	int fd = open(VM_JOURNAL_TEMP_PATH,
		O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC | O_NOFOLLOW, 0600);
	if(fd < 0) {
		return false;
	}
	bool ok = fchmod(fd, 0600) == 0;
	size_t length = strlen(state);
	size_t used = 0U;
	while(ok && used < length) {
		ssize_t count = write(fd, state + used, length - used);
		if(count < 0 && errno == EINTR) {
			continue;
		}
		if(count <= 0) {
			ok = false;
			break;
		}
		used += (size_t)count;
	}
	if(ok && fsync(fd) != 0) {
		ok = false;
	}
	if(close(fd) != 0) {
		ok = false;
	}
	if(!ok || rename(VM_JOURNAL_TEMP_PATH, VM_JOURNAL_PATH) != 0) {
		return false;
	}
	int directory = open(VM_BASE_PATH, O_RDONLY | O_DIRECTORY | O_CLOEXEC);
	if(directory < 0) {
		return false;
	}
	ok = fsync(directory) == 0;
	if(close(directory) != 0) {
		ok = false;
	}
	return ok;
}

static bool install_vm_options(alpm_handle_t *handle,
		const struct configuration *config)
{
	if(config->cache_dirs.count != 1U) {
		return false;
	}
	alpm_list_t *cachedirs = alpm_list_add(NULL, config->cache_dirs.items[0]);
	if(cachedirs == NULL) {
		return false;
	}
	int result = alpm_option_set_cachedirs(handle, cachedirs);
	alpm_list_free(cachedirs);
	return result == 0 && alpm_option_set_hookdirs(handle, NULL) == 0;
}

static int read_approved_input(char **output, size_t *output_length)
{
	char *buffer = malloc(MAX_APPROVED_INPUT + 1U);
	if(buffer == NULL) {
		return STATUS_FAILURE;
	}
	size_t used = 0U;
	while(used < MAX_APPROVED_INPUT) {
		ssize_t count = read(STDIN_FILENO, buffer + used,
			MAX_APPROVED_INPUT - used);
		if(count < 0 && errno == EINTR) {
			continue;
		}
		if(count < 0) {
			free(buffer);
			return STATUS_FAILURE;
		}
		if(count == 0) {
			break;
		}
		used += (size_t)count;
	}
	if(used == MAX_APPROVED_INPUT) {
		char extra;
		ssize_t count;
		do {
			count = read(STDIN_FILENO, &extra, 1U);
		} while(count < 0 && errno == EINTR);
		if(count < 0) {
			free(buffer);
			return STATUS_FAILURE;
		}
		if(count != 0) {
			free(buffer);
			return STATUS_STALE;
		}
	}
	if(used == 0U) {
		free(buffer);
		return STATUS_STALE;
	}
	buffer[used] = '\0';
	*output = buffer;
	*output_length = used;
	return STATUS_OK;
}

static bool plan_matches_approved(struct output_plan *plan,
		const char *approved, size_t approved_length)
{
	sort_plan(plan);
	size_t offset = 0U;
	for(size_t i = 0; i < plan->count; ++i) {
		size_t length = strlen(plan->records[i]);
		if(length > approved_length - offset ||
			memcmp(approved + offset, plan->records[i], length) != 0) {
			return false;
		}
		offset += length;
	}
	return offset == approved_length;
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
			!secure_root_file(signature) || alpm_pkg_get_base64_sig(package) == NULL ||
			alpm_pkg_load(handle, path, 1, ALPM_SIG_PACKAGE, &local) != 0 || local == NULL) {
			return false;
		}
		bool same = alpm_pkg_get_name(local) != NULL && alpm_pkg_get_version(local) != NULL &&
			strcmp(alpm_pkg_get_name(local), alpm_pkg_get_name(package)) == 0 &&
			strcmp(alpm_pkg_get_version(local), alpm_pkg_get_version(package)) == 0;
		if(alpm_pkg_free(local) != 0 || !same) {
			return false;
		}
	}
	return true;
}

static bool vm_sync_database_sha256(char output[65])
{
	char path[MAX_PATH_FIELD + 64U];
	if(!path_join(path, sizeof(path), VM_DB_PATH,
		"sync/waffle-fixture.db") || !secure_root_file(path)) {
		return false;
	}
	char *digest = alpm_compute_sha256sum(path);
	if(!sha256_field_ok(digest)) {
		free(digest);
		return false;
	}
	memcpy(output, digest, 65U);
	free(digest);
	return true;
}

static void free_prepare_details(alpm_list_t *details)
{
	if(details != NULL) {
		alpm_list_free_inner(details, free);
		alpm_list_free(details);
	}
}

static void report_apply_failure(const char *stage, alpm_handle_t *handle)
{
	const char *detail = handle == NULL ? NULL : alpm_strerror(alpm_errno(handle));
	if(detail != NULL && *detail != '\0') {
		(void)fprintf(stderr, "waffle-upgrade: %s: %s\n", stage, detail);
	} else {
		(void)fprintf(stderr, "waffle-upgrade: %s\n", stage);
	}
}

static int run_apply_approved(bool with_progress)
{
	struct vm_progress_stream progress = {.fd = -1};
	char *approved = NULL;
	size_t approved_length = 0U;
	int status = read_approved_input(&approved, &approved_length);
	if(status != STATUS_OK) {
		report_apply_failure("approval input rejected", NULL);
		return status;
	}
	(void)clearenv();
	(void)setenv("PATH", "/usr/bin:/bin", 1);
	(void)setenv("LC_ALL", "C", 1);
	if(!vm_config_file_is_fixed_and_trusted()) {
		report_apply_failure("fixed VM config gate failed", NULL);
		free(approved);
		return STATUS_FAILURE;
	}
	char *normalized = NULL;
	if(!run_pacman_conf(&normalized)) {
		report_apply_failure("pacman-conf failed", NULL);
		free(approved);
		return STATUS_FAILURE;
	}
	struct configuration config = {0};
	bool config_ok = parse_configuration(normalized, &config, true);
	free(normalized);
	if(!config_ok || !path_matches(config.db_path, VM_DB_PATH)) {
		report_apply_failure("VM config parse or DBPath check failed", NULL);
		free_configuration(&config);
		free(approved);
		return STATUS_FAILURE;
	}
	if(!vm_journal_is_recoverable()) {
		report_apply_failure("journal requires recovery before apply", NULL);
		free_configuration(&config);
		free(approved);
		return STATUS_RECOVERY_REQUIRED;
	}
	status = check_lock_file(config.db_path);
	if(status != STATUS_OK) {
		report_apply_failure("database lock is busy or unavailable", NULL);
		free_configuration(&config);
		free(approved);
		return status;
	}
	if(!vm_configuration_is_fixed(&config)) {
		report_apply_failure("fixture tree or fixed paths rejected", NULL);
		free_configuration(&config);
		free(approved);
		return STATUS_FAILURE;
	}
	struct callbacks callbacks = {0};
	callbacks.pause_mode = vm_pause_trigger();
	alpm_errno_t init_error = ALPM_ERR_OK;
	alpm_handle_t *handle = alpm_initialize(config.root_dir, config.db_path,
		&init_error);
	if(handle == NULL) {
		report_apply_failure("alpm initialization failed", NULL);
		status = init_error == ALPM_ERR_DB_NOT_FOUND || init_error == ALPM_ERR_DB_OPEN
			? STATUS_UNAVAILABLE : STATUS_FAILURE;
		if(check_lock_file(config.db_path) == STATUS_BUSY) {
			status = STATUS_BUSY;
		}
		free_configuration(&config);
		free(approved);
		return status;
	}
	if(alpm_option_set_logcb(handle, discard_log, NULL) != 0 ||
		alpm_option_set_eventcb(handle, observe_event, &callbacks) != 0 ||
		alpm_option_set_questioncb(handle, answer_question, &callbacks) != 0 ||
		alpm_option_set_fetchcb(handle, refuse_fetch, &callbacks) != 0 ||
		!install_options(handle, &config) || !install_vm_options(handle, &config)) {
		report_apply_failure("alpm options, callbacks, cache or hook setup failed", handle);
		status = classify_alpm_error(handle, config.db_path);
		(void)alpm_release(handle);
		free_configuration(&config);
		free(approved);
		return status;
	}
	char sync_db_sha256_before[65];
	if(!vm_sync_database_sha256(sync_db_sha256_before)) {
		report_apply_failure("fixed sync database is unavailable", handle);
		(void)alpm_release(handle);
		free_configuration(&config);
		free(approved);
		return STATUS_UNAVAILABLE;
	}
	if(!register_repositories(handle, &config)) {
		report_apply_failure("sync repository registration failed", handle);
		status = classify_alpm_error(handle, config.db_path);
		(void)alpm_release(handle);
		free_configuration(&config);
		free(approved);
		return status;
	}
	if(with_progress) {
		if(!vm_progress_stream_open(&progress)) {
			report_apply_failure("stdout progress pipe preflight failed", NULL);
			(void)alpm_release(handle);
			free_configuration(&config);
			free(approved);
			return STATUS_FAILURE;
		}
		callbacks.progress = &progress;
	}
	if(alpm_trans_init(handle, 0) != 0) {
		report_apply_failure("transaction lock acquisition failed", handle);
		status = classify_alpm_error(handle, config.db_path);
		vm_progress_stream_close(&progress);
		(void)alpm_release(handle);
		free_configuration(&config);
		free(approved);
		return status;
	}
	if(!vm_journal_is_recoverable()) {
		report_apply_failure("journal changed before lock acquisition", NULL);
		(void)alpm_trans_release(handle);
		vm_progress_stream_close(&progress);
		(void)alpm_release(handle);
		free_configuration(&config);
		free(approved);
		return STATUS_RECOVERY_REQUIRED;
	}
	char sync_db_sha256_after[65];
	if(!vm_sync_database_sha256(sync_db_sha256_after) ||
		strcmp(sync_db_sha256_before, sync_db_sha256_after) != 0) {
		report_apply_failure("sync database changed while acquiring transaction lock", handle);
		status = STATUS_STALE;
		(void)alpm_trans_release(handle);
		vm_progress_stream_close(&progress);
		(void)alpm_release(handle);
		free_configuration(&config);
		free(approved);
		return status;
	}
	if(alpm_sync_sysupgrade(handle, 0) != 0) {
		report_apply_failure("sysupgrade planning failed", handle);
		status = classify_owned_alpm_error(handle);
		(void)alpm_trans_release(handle);
		vm_progress_stream_close(&progress);
		(void)alpm_release(handle);
		free_configuration(&config);
		free(approved);
		return status;
	}
	alpm_list_t *details = NULL;
	int prepared = alpm_trans_prepare(handle, &details);
	free_prepare_details(details);
	struct output_plan plan = {0};
	if(prepared != 0) {
		report_apply_failure("transaction prepare failed", handle);
		status = classify_owned_alpm_error(handle);
	} else if(callbacks.required_choice) {
		report_apply_failure("transaction requires an unsupported choice", handle);
		status = STATUS_RESOLUTION;
	} else if(callbacks.callback_failure || callbacks.network_attempted ||
		!collect_plan(handle, &config, &callbacks, &plan, true)) {
		report_apply_failure("approved plan generation failed", handle);
		status = STATUS_FAILURE;
	} else if(!plan_matches_approved(&plan, approved, approved_length)) {
		report_apply_failure("approved plan is stale", handle);
		status = STATUS_STALE;
	} else if(!vm_cache_matches_transaction_packages(handle)) {
		report_apply_failure("verified package cache is unavailable", handle);
		status = STATUS_UNAVAILABLE;
	} else {
		status = STATUS_OK;
	}
	free(approved);
	bool commit_started = false;
	bool commit_journal_durable = false;
	if(status == STATUS_OK && !write_journal_state("in-progress\n")) {
		report_apply_failure("could not persist in-progress journal", NULL);
		status = STATUS_FAILURE;
	}
	if(status == STATUS_OK) {
		commit_started = true;
		if(with_progress) {
			vm_progress_emit(&progress, VM_PROGRESS_COMMIT_STARTED);
		}
		alpm_list_t *commit_details = NULL;
		if(alpm_trans_commit(handle, &commit_details) != 0) {
			report_apply_failure("transaction commit failed", handle);
			status = classify_owned_alpm_error(handle);
			(void)write_journal_state("failed\n");
		} else if(callbacks.callback_failure) {
			report_apply_failure("commit callback failed", handle);
			status = STATUS_FAILURE;
			(void)write_journal_state("failed\n");
		} else if(!write_journal_state("committed\n")) {
			report_apply_failure("could not persist committed journal", NULL);
			status = STATUS_FAILURE;
		} else {
			commit_journal_durable = true;
		}
		free_prepare_details(commit_details);
	}
	if(alpm_trans_release(handle) != 0 && status == STATUS_OK) {
		report_apply_failure("transaction release failed after commit", handle);
		status = STATUS_FAILURE;
	}
	if(alpm_release(handle) != 0 && status == STATUS_OK) {
		report_apply_failure("alpm handle release failed", NULL);
		status = STATUS_FAILURE;
	}
	if(with_progress && commit_started) {
		vm_progress_emit(&progress, status == STATUS_OK && commit_journal_durable
			? VM_PROGRESS_COMMITTED : VM_PROGRESS_RECOVERY_REQUIRED);
	}
	vm_progress_stream_close(&progress);
	free_plan(&plan);
	free_configuration(&config);
	return status;
}
#endif

static bool install_options(alpm_handle_t *handle, const struct configuration *config)
{
	if(alpm_option_set_gpgdir(handle, config->gpg_dir) != 0 ||
		alpm_option_set_default_siglevel(handle, config->default_signature_level) != 0) {
		return false;
	}
	if(config->architectures.count != 0U) {
		alpm_list_t *architectures = NULL;
		struct utsname system_name;
		for(size_t i = 0; i < config->architectures.count; ++i) {
			const char *arch = config->architectures.items[i];
			if(strcmp(arch, "auto") == 0) {
				if(uname(&system_name) != 0) {
					alpm_list_free(architectures);
					return false;
				}
				arch = system_name.machine;
			}
			bool duplicate = false;
			for(alpm_list_t *node = architectures; node != NULL; node = node->next) {
				if(strcmp(node->data, arch) == 0) {
					duplicate = true;
					break;
				}
			}
			if(!duplicate) {
				architectures = alpm_list_add(architectures, (void *)arch);
			}
		}
		int result = alpm_option_set_architectures(handle, architectures);
		alpm_list_free(architectures);
		if(result != 0) {
			return false;
		}
	}
	for(size_t i = 0; i < config->ignore_packages.count; ++i) {
		if(alpm_option_add_ignorepkg(handle, config->ignore_packages.items[i]) != 0) {
			return false;
		}
	}
	for(size_t i = 0; i < config->ignore_groups.count; ++i) {
		if(alpm_option_add_ignoregroup(handle, config->ignore_groups.items[i]) != 0) {
			return false;
		}
	}
	return true;
}

static bool register_repositories(alpm_handle_t *handle,
		const struct configuration *config)
{
	for(size_t i = 0; i < config->repository_count; ++i) {
		const struct repository *repo = &config->repositories[i];
		int siglevel = repo->signature_seen ? repo->signature_level : ALPM_SIG_USE_DEFAULT;
		alpm_db_t *database = alpm_register_syncdb(handle, repo->name, siglevel);
		if(database == NULL || alpm_db_get_valid(database) != 0 ||
			alpm_db_set_usage(database, repo->usage) != 0) {
			return false;
		}
		for(size_t n = 0; n < repo->servers.count; ++n) {
			if(alpm_db_add_server(database, repo->servers.items[n]) != 0) {
				return false;
			}
		}
		for(size_t n = 0; n < repo->cache_servers.count; ++n) {
			if(alpm_db_add_cache_server(database, repo->cache_servers.items[n]) != 0) {
				return false;
			}
		}
	}
	return true;
}

static bool is_held(const struct configuration *config, const char *name)
{
	for(size_t i = 0; i < config->hold_packages.count; ++i) {
		if(fnmatch(config->hold_packages.items[i], name, 0) == 0) {
			return true;
		}
	}
	return false;
}

static bool package_in_list(const alpm_list_t *packages, const char *name)
{
	for(const alpm_list_t *node = packages; node != NULL; node = node->next) {
		const char *candidate = alpm_pkg_get_name(node->data);
		if(candidate != NULL && strcmp(candidate, name) == 0) {
			return true;
		}
	}
	return false;
}

static bool collect_plan(alpm_handle_t *handle, const struct configuration *config,
		const struct callbacks *callbacks, struct output_plan *plan,
		bool include_digests)
{
	alpm_list_t *adds = alpm_trans_get_add(handle);
	alpm_list_t *removes = alpm_trans_get_remove(handle);
	alpm_db_t *local = alpm_get_localdb(handle);
	if(local == NULL) {
		return false;
	}
	for(alpm_list_t *node = adds; node != NULL; node = node->next) {
		alpm_pkg_t *package = node->data;
		const char *name = alpm_pkg_get_name(package);
		const char *version = alpm_pkg_get_version(package);
		alpm_db_t *database = alpm_pkg_get_db(package);
		const char *repository = database == NULL ? NULL : alpm_db_get_name(database);
		alpm_pkg_t *old_package = name == NULL ? NULL : alpm_db_get_pkg(local, name);
		const char *old_version = old_package == NULL ? "" : alpm_pkg_get_version(old_package);
		if(!field_ok(name, MAX_PACKAGE_FIELD, false) ||
			!field_ok(version, MAX_PACKAGE_FIELD, false) ||
			!field_ok(repository, MAX_REPO_NAME, false) ||
			!field_ok(old_version, MAX_PACKAGE_FIELD, true) ||
			!push_record(plan, "add\t%s\t%s\t%s\t%s\n", name, old_version,
				version, repository)) {
			return false;
		}
		if(include_digests) {
			const char *sha256 = alpm_pkg_get_sha256sum(package);
			if(!sha256_field_ok(sha256) ||
				!push_record(plan, "sha256\t%s\t%s\n", name, sha256)) {
				return false;
			}
		}
	}
	for(alpm_list_t *node = removes; node != NULL; node = node->next) {
		alpm_pkg_t *package = node->data;
		const char *name = alpm_pkg_get_name(package);
		const char *version = alpm_pkg_get_version(package);
		if(!field_ok(name, MAX_PACKAGE_FIELD, false) ||
			!field_ok(version, MAX_PACKAGE_FIELD, false) || is_held(config, name) ||
			!push_record(plan, "remove\t%s\t%s\n", name, version)) {
			return false;
		}
	}
	for(size_t i = 0; i < callbacks->replacement_count; ++i) {
		const struct replacement *replacement = &callbacks->replacements[i];
		if(package_in_list(removes, replacement->old_name) &&
			package_in_list(adds, replacement->new_name) &&
			!push_record(plan, "replace\t%s\t%s\n", replacement->old_name,
				replacement->new_name)) {
			return false;
		}
	}
	return true;
}

static int classify_alpm_error(alpm_handle_t *handle, const char *db_path)
{
	if(check_lock_file(db_path) == STATUS_BUSY) {
		return STATUS_BUSY;
	}
	return classify_owned_alpm_error(handle);
}

static int classify_owned_alpm_error(alpm_handle_t *handle)
{
	alpm_errno_t error = alpm_errno(handle);
	if(error == ALPM_ERR_UNSATISFIED_DEPS || error == ALPM_ERR_CONFLICTING_DEPS ||
		error == ALPM_ERR_FILE_CONFLICTS || error == ALPM_ERR_PKG_IGNORED) {
		return STATUS_RESOLUTION;
	}
	if(error == ALPM_ERR_DB_INVALID_SIG || error == ALPM_ERR_DB_INVALID ||
		error == ALPM_ERR_DB_NOT_FOUND || error == ALPM_ERR_DB_OPEN ||
		error == ALPM_ERR_GPGME) {
		return STATUS_UNAVAILABLE;
	}
	return STATUS_FAILURE;
}

static bool flush_plan(struct output_plan *plan)
{
	if(plan->count == 0U) {
		return true;
	}
	sort_plan(plan);
	for(size_t i = 0; i < plan->count; ++i) {
		size_t length = strlen(plan->records[i]);
		if(fwrite(plan->records[i], 1U, length, stdout) != length) {
			return false;
		}
	}
	return fflush(stdout) == 0;
}

int main(int argc, char **argv)
{
	(void)argv;
	bool approved_preview = false;
#if defined(WAFFLE_VM_UPGRADE)
	if(argc == 2 && strcmp(argv[1], "--preview-approved") == 0) {
		if(!vm_test_environment_is_valid(false)) {
			return STATUS_FAILURE;
		}
		approved_preview = true;
	} else if(argc == 2 && strcmp(argv[1], "--transaction-status") == 0) {
		if(!vm_test_environment_is_valid(true)) {
			return STATUS_FAILURE;
		}
		return run_transaction_status();
	} else if(argc == 2 && (strcmp(argv[1], "--apply-approved") == 0 ||
		strcmp(argv[1], "--apply-approved-with-progress") == 0)) {
		if(!vm_test_environment_is_valid(true)) {
			return STATUS_FAILURE;
		}
		return run_apply_approved(
			strcmp(argv[1], "--apply-approved-with-progress") == 0);
	}
#endif
	if((argc != 1 && !approved_preview) || getuid() == 0 || geteuid() == 0 ||
		getuid() != geteuid() ||
		getgid() != getegid()) {
		return STATUS_FAILURE;
	}
	(void)clearenv();
	(void)setenv("PATH", "/usr/bin:/bin", 1);
	(void)setenv("LC_ALL", "C", 1);

	struct configuration config = {0};
	char *normalized = NULL;
	if(!run_pacman_conf(&normalized)) {
		free_configuration(&config);
		return STATUS_FAILURE;
	}
	bool config_ok = parse_configuration(normalized, &config, approved_preview);
	free(normalized);
	if(!config_ok) {
		free_configuration(&config);
		return STATUS_FAILURE;
	}
#if defined(WAFFLE_VM_UPGRADE)
	if(approved_preview && !vm_configuration_is_fixed(&config)) {
		free_configuration(&config);
		return STATUS_FAILURE;
	}
#endif
	if(config.repository_count == 0U) {
		free_configuration(&config);
		return STATUS_UNAVAILABLE;
	}
	int status = check_lock_file(config.db_path);
	if(status != STATUS_OK) {
		free_configuration(&config);
		return status;
	}
	if(!validate_paths_and_cache(&config)) {
		free_configuration(&config);
		// An absent local or sync metadata file is an unavailable cached backend.
		char path[MAX_PATH_FIELD + MAX_REPO_NAME + 16U];
		if(path_join(path, sizeof(path), config.db_path, "local/ALPM_DB_VERSION")) {
			struct stat st;
			if(stat(path, &st) != 0) {
				return STATUS_UNAVAILABLE;
			}
		}
		for(size_t i = 0; i < config.repository_count; ++i) {
			const struct repository *repo = &config.repositories[i];
			if((repo->usage & (ALPM_DB_USAGE_INSTALL | ALPM_DB_USAGE_UPGRADE)) != 0) {
				char dbname[MAX_REPO_NAME + 4U];
				char sync_dir[MAX_PATH_FIELD + 8U];
				(void)snprintf(dbname, sizeof(dbname), "%s.db", repo->name);
				if(path_join(sync_dir, sizeof(sync_dir), config.db_path, "sync") &&
					path_join(path, sizeof(path), sync_dir, dbname)) {
					struct stat st;
					if(stat(path, &st) != 0) {
						return STATUS_UNAVAILABLE;
					}
				}
			}
		}
		return STATUS_FAILURE;
	}

	struct callbacks callbacks = {0};
	alpm_errno_t init_error = ALPM_ERR_OK;
	alpm_handle_t *handle = alpm_initialize(config.root_dir, config.db_path,
		&init_error);
	if(handle == NULL) {
		status = init_error == ALPM_ERR_DB_NOT_FOUND || init_error == ALPM_ERR_DB_OPEN
			? STATUS_UNAVAILABLE : STATUS_FAILURE;
		if(check_lock_file(config.db_path) == STATUS_BUSY) {
			status = STATUS_BUSY;
		}
		free_configuration(&config);
		return status;
	}
	if(alpm_option_set_logcb(handle, discard_log, NULL) != 0 ||
		alpm_option_set_eventcb(handle, observe_event, &callbacks) != 0 ||
		alpm_option_set_questioncb(handle, answer_question, &callbacks) != 0 ||
		alpm_option_set_fetchcb(handle, refuse_fetch, &callbacks) != 0 ||
		!install_options(handle, &config) || !register_repositories(handle, &config)) {
		status = classify_alpm_error(handle, config.db_path);
		(void)alpm_release(handle);
		free_configuration(&config);
		return status;
	}
	status = check_lock_file(config.db_path);
	if(status != STATUS_OK) {
		(void)alpm_release(handle);
		free_configuration(&config);
		return status;
	}
	if(alpm_trans_init(handle, ALPM_TRANS_FLAG_NOLOCK) != 0) {
		status = classify_alpm_error(handle, config.db_path);
		(void)alpm_release(handle);
		free_configuration(&config);
		return status;
	}
	if(alpm_sync_sysupgrade(handle, 0) != 0) {
		status = classify_alpm_error(handle, config.db_path);
		(void)alpm_trans_release(handle);
		(void)alpm_release(handle);
		free_configuration(&config);
		return status;
	}
	alpm_list_t *details = NULL;
	int prepared = alpm_trans_prepare(handle, &details);
	if(details != NULL) {
		alpm_list_free_inner(details, free);
		alpm_list_free(details);
	}
	struct output_plan plan = {0};
	if(prepared != 0) {
		status = classify_alpm_error(handle, config.db_path);
	} else if(callbacks.required_choice) {
		status = STATUS_RESOLUTION;
	} else if(callbacks.callback_failure || callbacks.network_attempted ||
		!collect_plan(handle, &config, &callbacks, &plan, approved_preview)) {
		status = STATUS_FAILURE;
	} else {
		status = STATUS_OK;
	}
	int lock_status = check_lock_file(config.db_path);
	if(lock_status != STATUS_OK) {
		status = lock_status;
	}
	if(alpm_trans_release(handle) != 0 && status == STATUS_OK) {
		status = STATUS_FAILURE;
	}
	if(alpm_release(handle) != 0 && status == STATUS_OK) {
		status = STATUS_FAILURE;
	}
	lock_status = check_lock_file(config.db_path);
	if(lock_status != STATUS_OK) {
		status = lock_status;
	}
	if(status == STATUS_OK && approved_preview &&
		!plan_within_limit(&plan, MAX_APPROVED_INPUT)) {
		status = STATUS_FAILURE;
	}
	if(status == STATUS_OK && !flush_plan(&plan)) {
		status = STATUS_FAILURE;
	}
	free_plan(&plan);
	free_configuration(&config);
	return status;
}
