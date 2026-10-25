#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Prepare a signed, local-only Flatpak fixture in an explicitly disposable container.

No public remote or application is downloaded. The generated signing key is
ephemeral test material, never a project/release signing key. Do not distribute
the private test-key directory with evidence.
"""
import hashlib
import json
from pathlib import Path
import subprocess

from validate_system import ROOT, command, require_container

require_container()
work = ROOT / ".local/flatpak-fixture"
work.mkdir(parents=True, mode=0o755)
keys = work / "gnupg"
keys.mkdir(mode=0o700)
command(["gpg", "--homedir", str(keys), "--batch", "--passphrase", "", "--quick-generate-key", "Waffle disposable fixture <fixture@example.invalid>", "ed25519", "sign", "1d"])
listing = command(["gpg", "--homedir", str(keys), "--with-colons", "--list-keys"], capture_output=True, text=True).stdout
fingerprint = next(line.split(":")[9] for line in listing.splitlines() if line.startswith("fpr:"))
public = work / "fixture.gpg"
with public.open("xb") as output:
    command(["gpg", "--homedir", str(keys), "--export", fingerprint], stdout=output)
app = work / "app"
for path in ("files/bin", "files/share/metainfo", "files/share/applications", "export"):
    (app / path).mkdir(parents=True, exist_ok=True)
(app / "metadata").write_text("[Application]\nname=org.example.WaffleTest\nruntime=org.example.Platform/x86_64/1\nsdk=org.example.Sdk/x86_64/1\ncommand=waffle-test\n")
(app / "files/bin/waffle-test").write_text("#!/bin/sh\nexit 0\n")
(app / "files/bin/waffle-test").chmod(0o755)
(app / "files/share/metainfo/org.example.WaffleTest.metainfo.xml").write_text('''<?xml version="1.0" encoding="UTF-8"?>
<component type="desktop-application"><id>org.example.WaffleTest</id>
<name>Waffle Fixture</name><summary>Read-only native adapter test</summary>
<metadata_license>CC0-1.0</metadata_license><project_license>Apache-2.0</project_license>
<description><p>A synthetic catalog entry for a disposable test.</p></description>
<launchable type="desktop-id">org.example.WaffleTest.desktop</launchable>
<releases><release version="1.0" date="2026-10-25"/></releases></component>
''')
(app / "files/share/applications/org.example.WaffleTest.desktop").write_text("[Desktop Entry]\nType=Application\nName=Waffle Fixture\nExec=waffle-test\n")
repo = work / "repo"
command(["flatpak", "build-export", "--arch=x86_64", f"--gpg-sign={fingerprint}", f"--gpg-homedir={keys}", str(repo), str(app), "stable"])
command(["flatpak", "build-update-repo", f"--gpg-sign={fingerprint}", f"--gpg-homedir={keys}", str(repo)])
command(["flatpak", "--system", "remote-add", f"--gpg-import={public}", "waffle-test-local", repo.as_uri()])
catalog = command(["flatpak", "--system", "remote-ls", "--app", "--columns=application:full,name:full,description:full,version:full,arch:full,branch:full", "--", "waffle-test-local"], capture_output=True, text=True)
(work / "catalog.tsv").write_text(catalog.stdout)
config = Path("/var/lib/flatpak/repo/config").read_bytes()
report = {"flatpak": command(["flatpak", "--version"], capture_output=True, text=True).stdout.strip(), "remote": "waffle-test-local", "kind": "signed local synthetic catalog, real Flatpak CLI", "catalog_sha256": hashlib.sha256(catalog.stdout.encode()).hexdigest(), "remote_config_sha256": hashlib.sha256(config).hexdigest(), "gpg_verification": "enabled (no verification bypass flags)", "public_key_fingerprint": fingerprint, "catalog": catalog.stdout, "limitation": "File remote does not populate the HTTP summary cache; this fixture does not establish --cached integration success."}
(work / "fixture.json").write_text(json.dumps(report, indent=2) + "\n")
print(json.dumps(report, indent=2))
