"""Negative control for scripts/bench/sync_equivalence.py: python scripts/bench/test_sync_equivalence.py

The comparison must catch a single differing edge or synthesis input, and a sync that did not
rerun synthesis must not pass as one that did.
"""
import sqlite3
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import sync_equivalence  # noqa: E402

SCHEMA = Path(__file__).resolve().parents[2] / 'crates' / 'codegraph-db' / 'src' / 'schema.sql'


def make_db(path: Path, edges, inputs):
    con = sqlite3.connect(path)
    con.executescript(SCHEMA.read_text(encoding='utf-8'))
    con.executemany('INSERT INTO edges (source, target, kind, metadata) VALUES (?, ?, ?, ?)', edges)
    con.executemany('INSERT INTO synthesis_inputs (file_path) VALUES (?)', [(f,) for f in inputs])
    con.commit()
    con.close()
    return str(path)


EDGES = [('a', 'b', 'calls', None), ('a', 'c', 'calls', '{"synthesizedBy":"go-implements"}')]
INPUTS = ['src/a.go']


class Compare(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.base = make_db(Path(self.dir.name) / 'base.db', EDGES, INPUTS)

    def tearDown(self):
        self.dir.cleanup()

    def head(self, edges, inputs):
        return make_db(Path(self.dir.name) / 'head.db', edges, inputs)

    def test_identical_databases_pass(self):
        same, _ = sync_equivalence.compare(self.base, self.head(EDGES, INPUTS))
        self.assertTrue(same)

    def test_one_missing_synthesized_edge_fails(self):
        same, lines = sync_equivalence.compare(self.base, self.head(EDGES[:1], INPUTS))
        self.assertFalse(same)
        self.assertIn('edges: base 2, head 1, missing 1, extra 0', lines)

    def test_one_extra_synthesis_input_fails(self):
        same, lines = sync_equivalence.compare(self.base, self.head(EDGES, INPUTS + ['src/b.go']))
        self.assertFalse(same)
        self.assertIn('synthesis_inputs: base 1, head 2, missing 0, extra 1', lines)

    def test_synthesized_edges_are_counted_by_pass(self):
        self.assertEqual(sync_equivalence.synthesized_by(self.base), {'go-implements': 1})


class PassThreads(unittest.TestCase):
    def test_a_sync_without_the_pass_line_reran_nothing(self):
        self.assertEqual(sync_equivalence.pass_threads('Synced 1 file\n'), [])

    def test_the_pass_line_gives_its_thread_count(self):
        line = '[phase-timing]     synthesis passes on 12 threads, slowest: jsxEdges 40ms\n'
        self.assertEqual(sync_equivalence.pass_threads(line), [12])



class Breakdown(unittest.TestCase):
    STDERR = (
        'Synced 1 file\n'
        '[phase-timing] sync-ref-load: 12ms (40 refs)\n'
        '[phase-timing] sync-failed-ref-retry: 300ms (9 refs)\n'
        '[phase-timing]     synthesis passes on 4 threads, slowest: cFnPtr 900ms\n'
    )

    def test_the_phase_lines_are_kept_in_order(self):
        self.assertEqual(sync_equivalence.phase_lines(self.STDERR), [
            '[phase-timing] sync-ref-load: 12ms (40 refs)',
            '[phase-timing] sync-failed-ref-retry: 300ms (9 refs)',
            '[phase-timing]     synthesis passes on 4 threads, slowest: cFnPtr 900ms',
        ])

    def test_only_top_level_phases_add_up(self):
        lines = sync_equivalence.phase_lines(self.STDERR)
        self.assertEqual(sync_equivalence.top_level_ms(lines), 312)

    def test_proc_status_gives_the_memory_fields_in_mb(self):
        status = 'Name:\tcodegraphV\nVmHWM:\t  204800 kB\nRssAnon:\t  102400 kB\nRssFile:\t   51200 kB\n'
        self.assertEqual(sync_equivalence.proc_status_mb(status), {'VmHWM': 200.0, 'RssAnon': 100.0, 'RssFile': 50.0})


if __name__ == '__main__':
    unittest.main()
