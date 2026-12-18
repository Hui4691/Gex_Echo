import copy
import unittest

from paired_transition import check_transition


def make_pair(gate=2):
    before = {
        "task": "task-1",
        "gen": 4,
        "rev": 7,
        "candidate": "cand-1",
        "approved_hash": "hash-1",
        "state": {
            "generation": 4,
            "rev": 7,
            "gate": gate,
            "state": "HUMAN" if gate == 2 else "REVIEW",
            "candidate": "cand-1",
            "task_id": "task-1",
        },
    }
    after = copy.deepcopy(before)
    after["state"].update(generation=5, rev=8, state="PLAN")
    return before, after


class CheckTransitionTests(unittest.TestCase):
    def assert_invalid(self, before, after, gate):
        with self.assertRaises(ValueError):
            check_transition(before, after, gate)

    def test_valid_gate_2(self):
        before, after = make_pair(2)
        self.assertIsNone(check_transition(before, after, 2))

    def test_valid_gate_3(self):
        before, after = make_pair(3)
        self.assertIsNone(check_transition(before, after, 3))

    def test_rev_may_increase_by_more_than_one(self):
        before, after = make_pair(2)
        after["state"]["rev"] = 100
        check_transition(before, after, 2)

    def test_extra_fields_are_independent(self):
        before, after = make_pair(3)
        before["extra"] = "left"
        after["extra"] = "right"
        before["state"]["left_only"] = 1
        after["state"]["right_only"] = 2
        before["state"]["shared_extra"] = "before"
        after["state"]["shared_extra"] = "after"
        check_transition(before, after, 3)

    def test_invalid_gate_argument(self):
        before, after = make_pair(2)
        for gate in (True, 1, 4, 2.0, "2", None):
            with self.subTest(gate=gate):
                self.assert_invalid(before, after, gate)

    def test_records_and_states_must_be_dicts(self):
        before, after = make_pair(2)
        self.assert_invalid([], after, 2)
        self.assert_invalid(before, None, 2)
        before["state"] = []
        self.assert_invalid(before, after, 2)

    def test_required_keys(self):
        before, after = make_pair(2)
        del before["approved_hash"]
        self.assert_invalid(before, after, 2)

        before, after = make_pair(2)
        del after["state"]["task_id"]
        self.assert_invalid(before, after, 2)

    def test_invalid_header_values(self):
        cases = (
            ("task", ""),
            ("task", 3),
            ("gen", True),
            ("gen", 0),
            ("gen", "4"),
            ("rev", False),
            ("rev", -1),
            ("candidate", ""),
            ("approved_hash", ""),
            ("approved_hash", 9),
        )
        for key, value in cases:
            with self.subTest(key=key, value=value):
                before, after = make_pair(2)
                before[key] = value
                if key in ("gen", "rev"):
                    after[key] = value
                    before["state"]["generation" if key == "gen" else "rev"] = value
                    after["state"]["generation" if key == "gen" else "rev"] = value
                self.assert_invalid(before, after, 2)

    def test_header_fields_must_match(self):
        for key, value in (
            ("task", "other-task"),
            ("gen", 5),
            ("rev", 8),
            ("candidate", "other-cand"),
            ("approved_hash", "other-hash"),
        ):
            with self.subTest(key=key):
                before, after = make_pair(2)
                after[key] = value
                self.assert_invalid(before, after, 2)

    def test_invalid_state_values(self):
        cases = (
            ("generation", True),
            ("generation", 0),
            ("rev", 0),
            ("gate", True),
            ("gate", 4),
            ("state", 1),
            ("candidate", ""),
            ("task_id", ""),
        )
        for key, value in cases:
            with self.subTest(key=key, value=value):
                before, after = make_pair(2)
                before["state"][key] = value
                self.assert_invalid(before, after, 2)

    def test_state_gate_must_match_gate_argument(self):
        before, after = make_pair(2)
        before["state"]["gate"] = 3
        after["state"]["gate"] = 3
        self.assert_invalid(before, after, 2)

    def test_state_identity_must_match_header(self):
        for key, value in (("task_id", "other-task"), ("candidate", "other-cand")):
            for side in ("before", "after"):
                with self.subTest(key=key, side=side):
                    before, after = make_pair(2)
                    target = before if side == "before" else after
                    target["state"][key] = value
                    self.assert_invalid(before, after, 2)

    def test_before_generation_and_rev(self):
        for key, value in (("generation", 3), ("rev", 6)):
            with self.subTest(key=key):
                before, after = make_pair(2)
                before["state"][key] = value
                self.assert_invalid(before, after, 2)

    def test_before_state_must_match_gate(self):
        for gate in (2, 3):
            for value in ("PLAN", "HUMAN" if gate == 3 else "REVIEW", ""):
                with self.subTest(gate=gate, value=value):
                    before, after = make_pair(gate)
                    before["state"]["state"] = value
                    self.assert_invalid(before, after, gate)

    def test_after_generation_must_be_gen_plus_one(self):
        for value in (4, 6, True, 0):
            with self.subTest(value=value):
                before, after = make_pair(2)
                after["state"]["generation"] = value
                self.assert_invalid(before, after, 2)

    def test_after_rev_must_increase(self):
        for value in (7, 6, 0, True):
            with self.subTest(value=value):
                before, after = make_pair(2)
                after["state"]["rev"] = value
                self.assert_invalid(before, after, 2)

    def test_after_state_must_be_plan(self):
        for value in ("HUMAN", "REVIEW", "plan", ""):
            with self.subTest(value=value):
                before, after = make_pair(3)
                after["state"]["state"] = value
                self.assert_invalid(before, after, 3)


if __name__ == "__main__":
    unittest.main()
