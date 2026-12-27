# SPDX-License-Identifier: Apache-2.0
"""Check installed-package guest results against the inputs selected before boot."""
from __future__ import annotations

import json

import validate_arch as native


def _match(actual: object, expected: object, section: str) -> None:
    # Python equality alone would accept 1 for true, 0 for false and 8.0 for 8.
    native.require(json.dumps(actual, sort_keys=True) == json.dumps(expected, sort_keys=True),
                   f"Invalid package guest evidence for {section}.")


def _unique_fields(pairs: list[tuple[str, object]]) -> dict:
    result = {}
    for key, value in pairs:
        native.require(key not in result, "Duplicate package guest report field.")
        result[key] = value
    return result


def parse_report(record: str, *, package_hash: str, upgrade_hash: str | None,
                 flatpak_reads: bool) -> dict:
    """Preserve failed reports for diagnosis. Require all requested checks for a pass."""
    report = json.loads(record, object_pairs_hook=_unique_fields)
    native.require(isinstance(report, dict) and type(report.get("schema_version")) is int
                   and report["schema_version"] == 1 and report.get("status") in ("passed", "failed")
                   and isinstance(report.get("observations"), dict), "Invalid package guest report.")
    if report["status"] == "failed":
        return report
    native.require("error" not in report, "Passing package guest reported an error.")
    data = report["observations"]
    _match(data.get("package_sha256"), package_hash, "initial package digest")
    for key in ("install_no_automatic_start_or_enable", "default_user_service_health",
                "installed_systemd_user_service_and_reads", "ordinary_uid_no_new_privileges_seccomp",
                "real_other_user_and_root_denied", "enable_restart_stop_start_disable_and_reinstall",
                "pacman_removal"):
        _match(data.get(key), "passed", key)
    _match(data.get("external_database_lock_preserved"),
           "passed (read only; no active transaction simulated)", "database lock")
    _match(data.get("app_updates_without_remote"), "unavailable", "missing remote")
    _match(data.get("delegated_reader"), {
        "pacman_observed": True, "no_new_privileges": True, "child_removed": True,
        "same_daemon": True, "direct_launcher": "refused",
    }, "delegated reader")
    if upgrade_hash is None:
        _match(data.get("package_upgrade"), "not tested (no second version supplied)", "single package")
        native.require("upgraded_installed_inventory" not in data, "Unexpected upgrade inventory.")
    else:
        _check_upgrade(data, upgrade_hash)
    if flatpak_reads:
        _match(data.get("packaged_flatpak_updates"), {
            "configured_remote": "waffle-fixture", "installed_user_apps": 2, "installed_system_apps": 1,
            "distinct_signed_catalogs": True, "distinct_commits": 10, "runtime_updates_per_scope": 1,
            "shared_runtime": {"runtime_scope": "system", "app_scope": "user",
                               "user_declarations": 1, "system_declarations": 0,
                               "opposite_lookups_refused": 2, "commits_unchanged": True},
            "cross_kind_lookup": "refused", "direct_runtime_apps_per_scope": 1,
            "runtime_apps_in_empty_system_scope": 0, "system_remote_missing": "refused",
            "matched_full_commits": True, "server_stopped": True, "exact_comparison": True,
            "cross_scope_lookup": "refused", "delegated_flatpak_seen": True, "children_removed": True,
            "commits_unchanged": True, "mutations_enabled": False,
        }, "packaged Flatpak reads")
    else:
        native.require("packaged_flatpak_updates" not in data, "Unrequested Flatpak report.")
    return report


def _check_upgrade(data: dict, digest: str) -> None:
    upgrade = data.get("package_upgrade")
    native.require(isinstance(upgrade, dict), "Missing package upgrade evidence.")
    old, new = upgrade.get("from"), upgrade.get("to")
    previous = upgrade.get("api_before")
    native.require(all(isinstance(v, str) and v.strip() for v in (old, new)) and old != new
                   and type(previous) is int and previous in (1, native.API_VERSION),
                   "Invalid package or API version transition.")
    _match(upgrade, {
        "from": old, "to": new, "sha256": digest, "automatic_restart": False,
        "api_before": previous, "api_after": native.API_VERSION,
        "cross_version_refusal_tested": previous != native.API_VERSION,
    }, "upgrade")
    inventory = data.get("upgraded_installed_inventory")
    total = inventory.get("total") if isinstance(inventory, dict) else None
    native.require(type(total) is int and total > 0, "Invalid upgrade inventory count.")
    _match(inventory, {
        "total": total, "page_size": min(total, native.PAGE_SIZE),
        "pages_checked": (total + native.PAGE_SIZE - 1) // native.PAGE_SIZE,
        "last_page_size": (total - 1) % native.PAGE_SIZE + 1, "matched_pacman": True,
    }, "inventory pages")
