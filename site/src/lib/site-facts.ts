/** One source for every release fact, metric and outbound link on the site. */
export const facts = {
	measuredOn: '18 December 2026',
	exactPass: '872/1170',
	brandThemeColor: '#10201f',
	repo: 'https://github.com/UntaDotMy/codegraphV',
	releases: 'https://github.com/UntaDotMy/codegraphV/releases',
	installShell:
		'curl -fsSL https://raw.githubusercontent.com/UntaDotMy/codegraphV/main/install-rust.sh | sh',
	installPowerShell:
		'irm https://raw.githubusercontent.com/UntaDotMy/codegraphV/main/install-rust.ps1 | iex',
} as const;

/** Measured retrieval accuracy; update only with new evidence. */
export const accuracy = [
	{ label: 'Recall', value: 0.7262 },
	{ label: 'Precision', value: 0.7993 },
	{ label: 'Completeness', value: 0.7632 },
] as const;

/** Labelled discovery comparison; accuracy lives only in the accuracy list above. */
export const comparison = [
	{
		title: 'MCP discovery, no-root tools/list',
		max: 8177,
		source: 'Bytes, linear scale. v0.0.16 installed binary compared with current main measured 18 December 2026; lower uses less agent context.',
		rows: [
			{ label: 'v0.0.16', value: 8177, display: '8,177 B', tone: 'old' },
			{ label: 'Current main', value: 1573, display: '1,573 B', tone: 'now' },
		],
	},
	{
		title: 'Discovery token proxy, bytes / 4',
		max: 2044,
		source: 'Size proxy from the measured discovery bytes above, not a provider tokenizer count; lower uses less agent context.',
		rows: [
			{ label: 'v0.0.16', value: 2044, display: '2,044', tone: 'old' },
			{ label: 'Current main', value: 393, display: '393', tone: 'now' },
		],
	},
] as const;
