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
