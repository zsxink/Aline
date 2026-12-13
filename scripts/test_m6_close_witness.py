"""关闭后的应用渲染帧证据自测，不代替原生生命周期对照。"""
import unittest

from m6_resource_lifecycle import close_witness


class CloseWitnessTests(unittest.TestCase):
    def setUp(self):
        self.first = dict(frame_id=1, mode="none", document_seq=0, window_id=7, utc_ns=1, revision=0)
        self.open = dict(self.first, frame_id=2, mode="visual", document_seq=1, utc_ns=3)
        self.closed = dict(self.open, frame_id=3, mode="none", utc_ns=6)
        self.proof = dict(kind="closed-frame", after="2", frame_id="3", mode="none", session_empty="true")
        self.ops = [dict(window_id="7", display_cutoff_epoch_ns="4")]

    def test_new_same_window_empty_frame_is_required(self):
        frames = [self.first, self.open, self.closed]
        self.assertEqual(close_witness([self.proof], frames, self.ops), 3)
        for bad in [[], [self.proof, self.proof], [dict(self.proof, session_empty="false")],
                    [dict(self.proof, frame_id="1")], [dict(self.proof, frame_id="2")]]:
            with self.assertRaises(ValueError):
                close_witness(bad, frames, self.ops)

    def test_missing_frame_reused_window_wrong_document_and_late_content_are_rejected(self):
        for suffix in ([], [dict(self.closed, window_id=8)], [dict(self.closed, mode="visual")],
                       [dict(self.closed, document_seq=2)], [dict(self.closed, utc_ns=4)],
                       [self.closed, dict(self.open, frame_id=4)]):
            with self.assertRaises(ValueError):
                close_witness([self.proof], [self.first, self.open, *suffix], self.ops)


if __name__ == "__main__":
    unittest.main()
