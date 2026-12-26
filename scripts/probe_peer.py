#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""A raw, read-only socket probe for real cross-user authorization tests."""
import json
from pathlib import Path
import sys

from validate_arch import API_VERSION, exchange

try:
    response = exchange(Path(sys.argv[1]), json.dumps({"version": API_VERSION, "id": 1, "operation": {"type": "health"}}).encode())
    outcome = response.get("outcome", {})
    result = "peer_denied" if outcome.get("status") == "error" and outcome.get("error", {}).get("code") == "unauthorized" else "unexpected_response"
except PermissionError:
    result = "filesystem_denied"
print(json.dumps({"result": result}))
