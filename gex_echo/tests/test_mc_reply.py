"""Offline Multica replies. Synthetic UUIDv7 timestamps share a displayed second."""

import unittest
from copy import deepcopy
from uuid import UUID

from gex_echo.multica import pick_reply


def uid(ms):
    return str(UUID(int=((1704067200000 + ms) << 80) | (7 << 76) | (2 << 62) | 1))


ISSUE, OWNER, ROOT, REPLY = uid(-5000), uid(-9000), uid(300), uid(340)
NOW = "2024-01-01T00:00:00+00:00"


def comment(text, *, id=REPLY, parent_id=ROOT, created_at=NOW, **fields):
    result = dict(
        id=id,
        issue_id=ISSUE,
        author_type="member",
        author_id=OWNER,
        content=text,
        type="comment",
        parent_id=parent_id,
        created_at=created_at,
        updated_at=created_at,
        revision=1,
        attachments=[],
        reactions=[],
    )
    return {**result, **fields}


class MulticaReplyTests(unittest.TestCase):
    def setUp(self):
        self.notice = comment(
            "第 1 关 · 需求分析 V1 R4，请回复本条通知。",
            id=ROOT,
            parent_id=None,
            attachments=[{"id": uid(201), "comment_id": ROOT, "issue_id": ISSUE}],
        )

    def pick(self, *others, state="HUMAN"):
        # CLI order is not authoritative. The service posts notices as a member too.
        return pick_reply([*others, deepcopy(self.notice)], self.notice, OWNER, state)

    def test_input_correction_requires_notice_or_matching_version(self):
        def pick(text, parent=None):
            item = comment(text, parent_id=parent)
            return pick_reply([self.notice, item], self.notice, OWNER, "NEEDS_INPUT", gate=2)

        command = "更正G1：按已确认的范围处理"
        self.assertEqual(pick(command, ROOT), ("reply", command, REPLY))
        self.assertEqual(pick("V1 R4 " + command), ("reply", command, REPLY))
        self.assertIsNone(pick(command))
        self.assertIsNone(pick("V1 R3 " + command))
        for invalid in ("更正G3：跳关", "更正G1： ", "更正G0：范围"):
            self.assertIsNone(pick(invalid, ROOT))
        self.assertEqual(
            pick("补充：修改第一关按钮只是示例"), ("answer", "修改第一关按钮只是示例", REPLY)
        )

    def test_direct_decision_preserves_original_text_and_id(self):
        for text in ("通过", "确认通过", "通过，复用 D1、D2", "退回：保留筛选条件"):
            with self.subTest(text=text):
                self.assertEqual(self.pick(comment(text)), ("reply", text, REPLY))

    def test_standalone_after_notice_including_uuidv7_tie_break(self):
        late = comment("通过", parent_id=None, id=uid(310))
        self.assertIsNone(self.pick(late))
        late["content"]="V1 R3 通过"
        self.assertIsNone(self.pick(late))
        late["content"]="V1 R4 通过"
        self.assertEqual(self.pick(late), ("reply", "通过", late["id"]))
        later = comment(
            "V1 R4 退回：重做",
            parent_id=None,
            id=uid(1400),
            created_at="2026-12-17T16:40:23+08:00",
        )
        self.assertEqual(self.pick(later), ("reply", "退回：重做", later["id"]))
        self.assertIsNone(self.pick(comment("通过", id=uid(200), parent_id=None)))
        old = comment(
            "通过",
            parent_id=None,
            id=uid(-1500),
            created_at="2026-12-17T16:40:20+08:00",
        )
        self.assertIsNone(self.pick(old))

    def test_a_late_reply_to_another_thread_is_never_a_new_decision(self):
        old_root = comment("历史版本", id=uid(150), parent_id=None)
        stale = comment("通过", parent_id=old_root["id"])
        self.assertIsNone(self.pick(old_root, stale))
        nested = comment("通过", parent_id=uid(330))
        self.assertIsNone(self.pick(comment("我还要看一下", id=uid(330)), nested))
        valid = comment("退回：调整边界", id=uid(360))
        for order in ((stale, valid), (valid, stale)):
            self.assertEqual(
                self.pick(*order), ("reply", valid["content"], valid["id"])
            )

    def test_only_unedited_personal_comments_on_the_same_issue(self):
        for fields in (
            {"issue_id": uid(22)},
            {"author_id": uid(24)},
            {"author_type": "agent"},
            {"source_task_id": uid(37)},
            {"quick_action_id": uid(38)},
            {"actor_source": "mcp"},
            {"type": "system"},
            {"attachments": [{"id": uid(39), "comment_id": REPLY}]},
            {"revision": 2},
            {"updated_at": "2026-12-17T16:40:27+08:00"},
            {"deleted_at": "2026-12-17T16:40:27+08:00"},
        ):
            for parent in (ROOT, None):
                with self.subTest(fields=fields, parent=parent):
                    self.assertIsNone(
                        self.pick(comment("通过", parent_id=parent, **fields))
                    )

    def test_human_requires_a_whole_decision(self):
        self.assertIsNone(self.pick())
        for text in (
            "确认",
            "通过吗",
            "> 通过",
            "不通过",
            "通过，但请先改",
            "退回：",
            "调整范围：先做列表",
            "终止：暂停",
            "重试",
            "补充：只做单图",
        ):
            with self.subTest(text=text):
                self.assertIsNone(self.pick(comment(text)))

    def test_arbitration_only_accepts_scope_or_termination(self):
        for text in ("调整范围：只做单图", "终止：需求取消"):
            self.assertEqual(
                self.pick(comment(text), state="ARBITRATION"), ("reply", text, REPLY)
            )
        for text in ("通过", "退回：改文案", "终止：", "重试"):
            self.assertIsNone(self.pick(comment(text), state="ARBITRATION"))

    def test_paused_only_accepts_retry(self):
        for state in (
            "PREVIEW_UNAVAILABLE",
            "MEDIA_UNAVAILABLE",
            "RUN_MISMATCH",
            "STALE_BINDING",
            "BLOCKED_RUNTIME",
        ):
            with self.subTest(state=state):
                self.assertEqual(
                    self.pick(comment("重试"), state=state), ("retry", "重试", REPLY)
                )
                self.assertIsNone(self.pick(comment("通过"), state=state))

    def test_clarification_prefix_or_direct_answer_only(self):
        expected = ("answer", "仅限本页", REPLY)
        for parent in (ROOT, None):
            msg = comment("补充：仅限本页", parent_id=parent)
            self.assertEqual(self.pick(msg, state="NEEDS_INPUT"), expected)
            self.assertIsNone(
                self.pick(comment("通过", parent_id=parent), state="NEEDS_INPUT")
            )
        self.assertEqual(self.pick(comment("仅限本页"), state="NEEDS_INPUT"), expected)
        self.assertIsNone(
            self.pick(comment("仅限本页", parent_id=None), state="NEEDS_INPUT")
        )
        self.assertIsNone(self.pick(comment("补充："), state="NEEDS_INPUT"))
        self.assertIsNone(
            self.pick(
                comment("补充：仅限本页", parent_id=uid(180)), state="NEEDS_INPUT"
            )
        )

    def test_no_commands_during_work_or_after_settlement(self):
        for state in ("WORK", "PLAN", "REVIEW", "CLOSED", "CANCELLED"):
            with self.subTest(state=state):
                self.assertIsNone(self.pick(comment("通过"), state=state))
                self.assertIsNone(self.pick(comment("重试"), state=state))
