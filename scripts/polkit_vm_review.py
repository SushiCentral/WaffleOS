# SPDX-License-Identifier: Apache-2.0
"""Single-use reviews for the disposable polkit exercise. No OS integration here."""
from __future__ import annotations

from dataclasses import dataclass
import re
import secrets
import time

ACTION = "org.waffleos.validation.upgrade"
BUS_NAME = "org.waffleos.Validation"
INTERFACE = BUS_NAME + ".Upgrade"
OBJECT = "/org/waffleos/Validation/Upgrade"
ALLOWED_USERS = (10001, 10002)  # Both exercise polkit. Only 10001 can obtain approval.
MAX_REVIEWS = 8
REVIEW_SECONDS = 120
PLAN = re.compile(
    r"add\twaffle-upgrade-fixture\t1\.0-1\t2\.0-1\twaffle-fixture\n"
    r"sha256\twaffle-upgrade-fixture\t[0-9a-f]{64}\n"
)


class Refusal(Exception):
    """Only fixed reason codes are sent across the bus."""


@dataclass(frozen=True)
class Review:
    sender: str
    uid: int
    token: str
    plan: str
    deadline: float


class Reviews:
    """The service owns this table and dispatches requests on one main loop."""

    def __init__(self, clock=time.monotonic):
        self._clock = clock
        self._pending: dict[str, Review] = {}

    def discard(self, sender: str) -> bool:
        return self._pending.pop(sender, None) is not None

    def reserve(self, sender: str, uid: int, preview) -> Review:
        now = self._clock()
        self._pending = {s: r for s, r in self._pending.items() if r.deadline > now}
        if not re.fullmatch(r":[0-9]{1,10}\.[0-9]{1,10}", sender) or uid not in ALLOWED_USERS:
            raise Refusal("Caller")
        if sender in self._pending or len(self._pending) >= MAX_REVIEWS:
            raise Refusal("Busy")
        plan = preview()
        if len(plan) > 256 or not PLAN.fullmatch(plan):
            raise Refusal("Stale")
        record = Review(sender, uid, secrets.token_hex(24), plan, self._clock() + REVIEW_SECONDS)
        self._pending[sender] = record
        return record

    def consume(self, sender: str, uid: int, token: str) -> Review:
        record = self._pending.get(sender)
        if (not record or record.uid != uid or len(token) != 48 or not token.isascii()
                or not secrets.compare_digest(record.token, token)):
            raise Refusal("Unknown")
        self.discard(sender)
        self.validate(record, uid)
        return record

    def validate(self, record: Review, uid: int) -> None:
        if uid != record.uid or self._clock() >= record.deadline:
            raise Refusal("Expired")

    def apply(self, sender: str, token: str, reviewed: str, identity, preview, authorize, commit) -> None:
        record = self.consume(sender, identity(sender), token)
        if len(reviewed) > 256 or reviewed != record.plan or preview() != record.plan:
            raise Refusal("Stale")
        self.validate(record, identity(sender))
        if authorize(record) is not True:
            raise Refusal("Denied")
        # Even a successful decision is useless if the request, owner or
        # repository has changed while the authority was considering it.
        if preview() != record.plan:
            raise Refusal("Stale")
        self.validate(record, identity(sender))
        commit(record.plan)
