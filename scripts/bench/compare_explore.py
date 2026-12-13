"""Compare two `cargo xtask bench` reports query by query: recall and answer tokens, base -> head.

    python scripts/bench/compare_explore.py BASE.json HEAD.json [TITLE]

Prints a Markdown table (for the step summary). Information, not a gate: exits 0.
"""
import json
import statistics
import sys


def rows(path):
    report = json.load(open(path, encoding='utf-8'))
    return {(repo, q['id']): q for repo, data in report['repos'].items() for q in data['arms'].get('rust', []) if 'id' in q}


def aggregate(path):
    report = json.load(open(path, encoding='utf-8'))
    if report.get('aggregate_only') is not True:
        raise SystemExit(f'{path}: not an aggregate-only report')
    return report


def main() -> int:
    args = sys.argv[1:]
    if args and args[0] == '--aggregate':
        base, head = aggregate(args[1]), aggregate(args[2])
        title = args[3] if len(args) > 3 else 'Held-out aggregate'
        delta = head['mean_recall'] - base['mean_recall']
        ratio = head['median_tokens'] / base['median_tokens'] if base['median_tokens'] else float('inf')
        print(f'### {title}: base -> head\n')
        print(f"n: {base['n']} -> {head['n']}")
        print(f"mean_recall: {base['mean_recall']!r} -> {head['mean_recall']!r}")
        print(f"mean_recall_delta: {delta!r}")
        print(f"median_tokens: {base['median_tokens']!r} -> {head['median_tokens']!r}")
        print(f"median_token_ratio: {ratio!r}")
        print(f"error_count: {base['error_count']} -> {head['error_count']}")
        print(f"recall_gate_delta_ge_0: {'PASS' if delta >= 0 else 'FAIL'}")
        print(f"token_gate_ratio_le_1_02: {'PASS' if ratio <= 1.02 else 'FAIL'}")
        valid = base['n'] == head['n'] == 11 and base['error_count'] == head['error_count'] == 0
        print(f"aggregate_valid_n11_zero_errors: {'PASS' if valid else 'FAIL'}")
        return 0
    base, head = rows(sys.argv[1]), rows(sys.argv[2])
    title = sys.argv[3] if len(sys.argv) > 3 else 'Explore'
    print(f'### {title}: base -> head\n')
    print('| repo | id | query | recall | tokens |')
    print('|---|---|---|---|---|')
    for key in sorted(base.keys() | head.keys()):
        b, h = base.get(key, {}), head.get(key, {})
        q = (h or b).get('query', '')
        rec = f"{b.get('recall', '-')} -> {h.get('recall', '-')}"
        tok = f"{b.get('out_tokens', '-')} -> {h.get('out_tokens', '-')}"
        mark = ' **' if b.get('recall') != h.get('recall') else ''
        print(f'| {key[0]} | {key[1]}{mark} | {q} | {rec} | {tok} |')
    for name, data in (('base', base), ('head', head)):
        recall = [q['recall'] for q in data.values() if 'recall' in q]
        tokens = [q['out_tokens'] for q in data.values() if 'out_tokens' in q]
        if recall:
            print(f'\n{name}: mean recall {statistics.mean(recall):.3f}, median tokens {statistics.median(tokens):.0f}')
    return 0


if __name__ == '__main__':
    sys.exit(main())
