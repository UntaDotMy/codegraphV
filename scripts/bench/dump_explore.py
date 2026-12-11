"""Save each question's explore answer, for reading why a target was or was not shown.

    python scripts/bench/dump_explore.py BIN WORK QUESTIONS.json OUT_DIR

WORK is a `cargo xtask bench --work` folder (indexed copies at WORK/<repo>/rust). Writes
OUT_DIR/<id>.txt and prints, per question, which targets' names appear in the answer.
"""
import json
import pathlib
import subprocess
import sys


def main() -> int:
    binary, work, questions, out = sys.argv[1:5]
    out_dir = pathlib.Path(out)
    out_dir.mkdir(parents=True, exist_ok=True)
    spec = json.load(open(questions, encoding='utf-8'))
    for repo in spec['repos']:
        root = pathlib.Path(work) / repo['name'] / 'rust'
        for q in repo['queries']:
            text = subprocess.run([binary, 'explore', q['q']], cwd=root, capture_output=True, text=True, encoding='utf-8').stdout
            (out_dir / f"{q['id']}.txt").write_text(text, encoding='utf-8')
            names = [t.split('@')[0] for t in q['targets']]
            seen = [n for n in names if n in text]
            print(f"{q['id']}: {len(text)} chars; target names present {seen} of {names}")
    return 0


if __name__ == '__main__':
    sys.exit(main())
