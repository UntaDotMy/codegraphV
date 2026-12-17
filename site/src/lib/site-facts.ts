/** One source for every release fact, metric and outbound link on the site. */
export const facts = {
	version: 'v0.0.16',
	platforms: 'x64 only',
	gate: '1.0',
	gateStatus: 'FAIL',
	exactPass: '872/1170',
	/* Mirrors --cgv-brand-plate; meta theme-color cannot read CSS variables. */
	brandThemeColor: '#0e242b',
	repo: 'https://github.com/UntaDotMy/codegraphV',
	releases: 'https://github.com/UntaDotMy/codegraphV/releases',
	installShell:
		'curl -fsSL https://raw.githubusercontent.com/UntaDotMy/codegraphV/main/install-rust.sh | sh',
	installPowerShell:
		'irm https://raw.githubusercontent.com/UntaDotMy/codegraphV/main/install-rust.ps1 | iex',
} as const;

/** Measured retrieval accuracy against the 1.0 gate; update only with new evidence. */
export const accuracy = [
	{ label: 'Recall', value: 0.7262 },
	{ label: 'Precision', value: 0.7993 },
	{ label: 'Completeness', value: 0.7632 },
] as const;

/** Labelled comparison stages; estimates stay marked until merged and measured. */
export const comparison = [
	{
		title: 'MCP discovery, no-root tools/list',
		max: 8177,
		source: 'Bytes, linear scale. v0.0.16 installed binary, then compact main measured 18 December 2026. The 1,703 B stage is an unmerged slice, not in v0.0.16.',
		rows: [
			{ label: 'v0.0.16', value: 8177, display: '8,177 B', tone: 'old' },
			{ label: 'Compact main', value: 1902, display: '1,902 B', tone: 'now' },
			{ label: 'Slice, unmerged', value: 1703, display: '1,703 B', tone: 'estimate' },
		],
	},
	{
		title: 'Discovery tokens, o200k estimate',
		max: 1850,
		source: 'Tools plus instructions. v0.0.16 installed binary measured; compact stages are estimates from the same audit, not a release claim.',
		rows: [
			{ label: 'v0.0.16', value: 1850, display: '1,850', tone: 'old' },
			{ label: 'Compact main', value: 541, display: '~541', tone: 'now' },
			{ label: 'Slice, unmerged', value: 484, display: '~484', tone: 'estimate' },
		],
	},
	{
		title: 'Accuracy against the 1.0 gate',
		max: 1,
		source: `GT v4, 1,170 tasks, measured 18 December 2026 on main. Exact pass ${facts.exactPass}. Gate ${facts.gate} ${facts.gateStatus}.`,
		rows: [
			...accuracy.map((metric) => ({
				label: metric.label,
				value: metric.value,
				display: metric.value.toFixed(4),
				tone: 'now' as const,
			})),
			{ label: 'Gate', value: 1, display: '1.0000', tone: 'old' as const },
		],
	},
] as const;

