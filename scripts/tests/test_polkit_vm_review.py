# SPDX-License-Identifier: Apache-2.0
"""Review lifetime, identity and denial tests. No access to the system bus."""
import sys
from pathlib import Path
import unittest
from unittest.mock import Mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from polkit_vm_review import MAX_REVIEWS, REVIEW_SECONDS, Refusal, Reviews

PLAN = ("add\twaffle-upgrade-fixture\t1.0-1\t2.0-1\twaffle-fixture\n"
        "sha256\twaffle-upgrade-fixture\t" + "a" * 64 + "\n")


class ReviewsTest(unittest.TestCase):
    def setUp(self):
        self.now = 100
        self.reviews = Reviews(clock=lambda: self.now)
        self.identity = Mock(return_value=10001)
        self.preview = Mock(return_value=PLAN)
        self.authorize = Mock(return_value=True)
        self.commit = Mock()
        self.review = self.reviews.reserve(":1.7", 10001, self.preview)

    def apply(self, *, sender=":1.7", token=None, plan=PLAN):
        self.reviews.apply(sender, self.review.token if token is None else token,
                           plan, self.identity, self.preview, self.authorize, self.commit)

    def test_confirm_exact_review_once(self):
        self.apply()
        with self.assertRaisesRegex(Refusal, "Unknown"):
            self.apply()
        self.commit.assert_called_once_with(PLAN)
        self.authorize.assert_called_once_with(self.review)
        self.assertEqual(self.preview.call_count, 3)

    def test_refuse_untrusted_identity_or_noncanonical_preview(self):
        for name, uid in (("org.example.Sender", 10001), (":1.9", 0), (":1.11", 10003)):
            with self.assertRaisesRegex(Refusal, "Caller"):
                self.reviews.reserve(name, uid, self.preview)
        for plan in ("", PLAN[:-1], PLAN * 2, PLAN.replace("1.0-1", "0.1"),
                     PLAN.replace("a" * 64, "a" * 63), PLAN.replace("fixture", "wrong")):
            with self.assertRaisesRegex(Refusal, "Stale"):
                self.reviews.reserve(":1.10", 10001, lambda: plan)
        self.assertEqual(self.preview.call_count, 1)

    def test_wrong_sender_uid_or_token_does_not_consume_owner_review(self):
        with self.assertRaisesRegex(Refusal, "Unknown"):
            self.apply(sender=":1.8")
        self.identity.return_value = 10002
        with self.assertRaisesRegex(Refusal, "Unknown"):
            self.apply()
        self.identity.return_value = 10001
        for value in ("", "a" * 1024, "☃" * 48, "z" * 48):
            with self.assertRaisesRegex(Refusal, "Unknown"):
                self.apply(token=value)
        self.authorize.assert_not_called()
        self.apply()
        self.commit.assert_called_once_with(PLAN)

    def test_tampering_consumes_review_before_authorization(self):
        with self.assertRaisesRegex(Refusal, "Stale"):
            self.apply(plan=PLAN + "approved=true")
        with self.assertRaisesRegex(Refusal, "Unknown"):
            self.apply()
        self.authorize.assert_not_called()
        self.commit.assert_not_called()

    def test_plan_drift_before_or_during_authorization(self):
        self.preview.side_effect = ["changed", PLAN, PLAN, "changed"]
        with self.assertRaisesRegex(Refusal, "Stale"):
            self.apply()
        self.authorize.assert_not_called()
        self.review = self.reviews.reserve(":1.7", 10001, self.preview)
        with self.assertRaisesRegex(Refusal, "Stale"):
            self.apply()
        self.authorize.assert_called_once()
        self.commit.assert_not_called()

    def test_denied_cancelled_or_indeterminate_never_becomes_approval(self):
        for result in (False, None, 1, "yes", TimeoutError()):
            self.authorize.side_effect = [result]
            with self.assertRaises((Refusal, TimeoutError)):
                self.apply()
            with self.assertRaisesRegex(Refusal, "Unknown"):
                self.apply()
            self.review = self.reviews.reserve(":1.7", 10001, self.preview)
        self.commit.assert_not_called()

    def test_sender_lost_or_reassigned_during_authorization(self):
        self.identity.side_effect = [10001, 10001, 10002]
        with self.assertRaisesRegex(Refusal, "Expired"):
            self.apply()
        self.commit.assert_not_called()

    def test_expiration_even_when_authority_returns_yes(self):
        def after_deadline(_record):
            self.now += REVIEW_SECONDS
            return True
        self.authorize.side_effect = after_deadline
        with self.assertRaisesRegex(Refusal, "Expired"):
            self.apply()
        self.commit.assert_not_called()

    def test_cancel_or_disconnect_invalidates_review(self):
        self.reviews.consume(":1.7", 10001, self.review.token)
        with self.assertRaisesRegex(Refusal, "Unknown"):
            self.apply()
        self.review = self.reviews.reserve(":1.7", 10001, self.preview)
        self.reviews.discard(":1.7")
        with self.assertRaisesRegex(Refusal, "Unknown"):
            self.apply()
        self.authorize.assert_not_called()

    def test_capacity_and_expiration_checked_before_preview(self):
        for i in range(MAX_REVIEWS - 1):
            self.reviews.reserve(f":2.{i}", 10002, self.preview)
        for name in (":2.99", ":1.7"):
            with self.assertRaisesRegex(Refusal, "Busy"):
                self.reviews.reserve(name, 10001, self.preview)
        self.assertEqual(self.preview.call_count, MAX_REVIEWS)
        self.now += REVIEW_SECONDS
        self.reviews.reserve(":2.99", 10002, self.preview)
        with self.assertRaisesRegex(Refusal, "Unknown"):
            self.apply()
