import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';

const root = new URL('..', import.meta.url).pathname;
/** @param p: site-relative file path. */
const read = (p) => readFileSync(join(root, p), 'utf8');
let failures = 0;
/** @param msg: failure message. */
const fail = (msg) => { failures++; console.error(`FAIL ${msg}`); };

/** @param hex: sRGB hex colour. */
function luminance(hex) {
	/** @param i: hex pair offset. */
	const raw = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255);
	/** @param v: sRGB channel value. */
	const c = raw.map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
	return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
}
/** @param a: foreground hex; @param b: background hex. */
function ratio(a, b) {
	const [x, y] = [luminance(a), luminance(b)];
	return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
}

const tokensCss = read('src/styles/tokens.css');
/** @param block: CSS block text holding custom properties. */
function vars(block) {
	const out = {};
	for (const m of block.matchAll(/(--[\w-]+):\s*(#[0-9a-fA-F]{6})/g)) out[m[1]] = m[2].toLowerCase();
	return out;
}
const brand = vars(tokensCss.split(":root[data-theme='light']")[0]);
const light = { ...brand, ...vars(tokensCss.split(":root[data-theme='dark']")[0]) };
const dark = { ...brand, ...vars(tokensCss.split(":root[data-theme='dark']")[1]) };

const pairs = [
	['--cgv-ink', '--cgv-bg'], ['--cgv-ink', '--cgv-surface'],
	['--cgv-ink', '--cgv-accent-soft'], ['--cgv-muted', '--cgv-bg'],
	['--cgv-muted', '--cgv-surface'], ['--cgv-accent-text', '--cgv-bg'],
	['--cgv-accent-text', '--cgv-surface'], ['--cgv-accent-text', '--cgv-accent-soft'],
	['--cgv-copper-text', '--cgv-bg'], ['--cgv-copper-text', '--cgv-surface'],
	['--cgv-warn-text', '--cgv-warn-soft'], ['--cgv-warn-text', '--cgv-surface'],
	['--cgv-accent-ink', '--cgv-accent'], ['--sl-color-gray-3', '--cgv-bg'],
	['--sl-color-gray-3', '--cgv-surface'], ['--sl-color-gray-4', '--cgv-bg'],
	['--sl-color-gray-4', '--cgv-surface'],
];
for (const [name, theme] of [['light', light], ['dark', dark]]) {
	for (const [fg, bg] of pairs) {
		const r = ratio(theme[fg], theme[bg]);
		console.log(`${name} ${fg} on ${bg}: ${r.toFixed(2)}`);
		if (r < 4.5) fail(`contrast ${name} ${fg} on ${bg} = ${r.toFixed(2)} < 4.5`);
	}
}
for (const [fg, bg] of [
	['--cgv-brand-accent', '--cgv-brand-plate'],
	['--cgv-brand-ink', '--cgv-brand-plate'],
	['--cgv-brand-on-accent', '--cgv-brand-accent'],
	['--cgv-brand-on-accent', '--cgv-brand-accent-hover'],
	['--cgv-code-ink', '--cgv-code-bg'],
]) {
	const theme = fg.startsWith('--cgv-code') ? light : brand;
	const r = ratio(theme[fg], theme[bg]);
	console.log(`brand ${fg} on ${bg}: ${r.toFixed(2)}`);
	if (r < 4.5) fail(`contrast brand ${fg} on ${bg} = ${r.toFixed(2)} < 4.5`);
}

/** @param dir: directory to walk for source files. */
function walk(dir) {
	return readdirSync(join(root, dir)).flatMap((name) => {
		const p = join(dir, name);
		return statSync(join(root, p)).isDirectory() ? walk(p) : [p];
	});
}
const allSources = [...walk('src'), ...walk('public'), 'astro.config.mjs', 'README.md'];
/** @param f: candidate source path. */
const sources = allSources.filter((f) => /\.(astro|ts|css|md|mjs|svg|webmanifest)$/.test(f));
const brandValues = new Set(Object.values(brand));
for (const file of sources) {
	if (file === 'src/styles/tokens.css') continue;
	for (const m of read(file).matchAll(/#[0-9a-fA-F]{6}\b/g)) {
		const hex = m[0].toLowerCase();
		const brandAssets = ['public/favicon.svg', 'public/favicon-16.svg',
			'public/app-icon.svg', 'public/site.webmanifest'];
		const allowed = (brandAssets.includes(file) && brandValues.has(hex))
			|| (file === 'astro.config.mjs' && (hex === dark['--cgv-line'] || hex === brand['--cgv-brand-plate']))
			|| (file === 'src/lib/site-facts.ts' && hex === brand['--cgv-brand-plate']);
		if (!allowed) fail(`hex literal ${hex} outside tokens.css in ${file}`);
	}
}

const facts = read('src/lib/site-facts.ts');
/** @param m: accuracy value match. */
const accuracyValues = [...facts.matchAll(/value: (0\.\d{4})/g)].map((m) => m[1]);
const exactPass = facts.match(/exactPass: '([\d/]+)'/)[1];
for (const file of sources) {
	if (file === 'src/lib/site-facts.ts') continue;
	const text = read(file);
	for (const m of text.matchAll(/\b0\.\d{4}\b|\b\d{3,}\/\d{3,}\b/g)) {
		const synced = file === 'README.md' && (accuracyValues.includes(m[0]) || m[0] === exactPass);
		if (!synced) fail(`hardcoded accuracy ${m[0]} in ${file}; use AccuracyFacts/site-facts`);
	}
	for (const old of ['0.7218', '0.8006']) {
		if (text.includes(old)) fail(`stale accuracy ${old} in ${file}`);
	}
}

const trace = read('src/components/GraphTrace.astro');
/** @param m: GraphTrace rect match. */
const nodes = [...trace.matchAll(/<rect x="(\d+)" y="(\d+)" width="(\d+)" height="36"/g)].map((m) => ({ x: +m[1], y: +m[2], w: +m[3], h: 36 }));
for (let i = 0; i < nodes.length; i++) {
	for (let j = i + 1; j < nodes.length; j++) {
		const a = nodes[i]; const b = nodes[j];
		const dx = Math.max(0, Math.max(a.x - (b.x + b.w), b.x - (a.x + a.w)));
		const dy = Math.max(0, Math.max(a.y - (b.y + b.h), b.y - (a.y + a.h)));
		const gap = Math.hypot(dx, dy);
		if (gap < 8) fail(`GraphTrace node gap ${gap.toFixed(1)} < 8 between nodes ${i} and ${j}`);
	}
}
console.log(`GraphTrace nodes: ${nodes.length}, all pair gaps >= 8 checked`);
for (const needle of ["['index.astro', 'site-facts.ts']", 'M320 78 L320 258',
	'InstallBar and site-facts.ts', 'Edges shown']) {
	if (!trace.includes(needle)) fail(`GraphTrace missing ${needle}`);
}
/** @param f: candidate source path. */
const styleSources = sources.filter((f) => /\.(astro|css)$/.test(f));
for (const file of styleSources) {
	const text = read(file);
	if (/border-radius:\s*999px/.test(text)) fail(`capsule radius 999px in ${file}`);
	if (/\b(pill|badge|chip)\b/i.test(text)) fail(`pill/badge/chip naming in ${file}`);
	if (/box-shadow:(?!\s*none\b)/.test(text)) fail(`decorative shadow in ${file}`);
	if (/(?<!repeating-)linear-gradient|radial-gradient/.test(text)) fail(`gradient fill in ${file}`);
}
for (const m of tokensCss.matchAll(/--cgv-radius[\w-]*:\s*(\d+)px/g)) {
	if (+m[1] > 2) fail(`radius token ${m[0]} exceeds 2px ledger cap`);
}
const logoMark = read('src/components/LogoMark.astro');
for (const needle of ['viewBox="0 0 64 64"', 'M16 14 L32 48 L48 14',
	'M32 48 L48 14', 'rotate(45 32 50)', '--cgv-brand-copper']) {
	if (!logoMark.includes(needle)) fail(`LogoMark missing approved geometry ${needle}`);
}
for (const file of ['public/favicon.svg', 'public/favicon-16.svg',
	'public/app-icon.svg', 'public/apple-touch-icon.png',
	'public/icon-192.png', 'public/icon-512.png', 'public/site.webmanifest']) {
	if (!allSources.includes(file)) fail(`missing brand asset ${file}`);
}
for (const file of ['public/video/codegraphV.mp4',
	'public/video/codegraphV-poster.png']) {
	if (!allSources.includes(file)) fail(`missing video asset ${file}`);
}
if (!logoMark.includes('aria-hidden="true"') || logoMark.includes('aria-label')) {
	fail('LogoMark must be aria-hidden inside labelled links');
}
const landing = read('src/pages/index.astro');
for (const file of sources) {
	const text = read(file);
	if (/limitation|below the .* gate|gate .*FAIL|unsupported platform/i.test(text)) {
		fail(`limitation presentation in ${file}; present advantages and labelled measurements`);
	}
}
for (const stale of ['facts.version', 'facts.platforms', 'facts.gateStatus']) {
	if (landing.includes(stale)) fail(`landing hero must lead with advantages, found ${stale}`);
}
for (const needle of ['${base}/video/codegraphV.mp4',
	'${base}/video/codegraphV-poster.png', 'preload="metadata"',
	'aria-label="18-second silent codegraphV demo']) {
	if (!landing.includes(needle)) fail(`landing video missing ${needle}`);
}
const astroConfig = read('astro.config.mjs');
if (!astroConfig.includes("borderRadius: '2px'") || astroConfig.includes('14px')) {
	fail('Expressive Code borderRadius must match the 2px radius cap');
}
for (const needle of ['${base}/favicon-16.svg', '${base}/site.webmanifest',
	'${base}/apple-touch-icon.png']) {
	if (!astroConfig.includes(needle)) fail(`Starlight head must follow base: ${needle}`);
}
const manifest = read('public/site.webmanifest');
for (const needle of ['"sizes":"192x192"', '"src":"icon-192.png"',
	'"sizes":"512x512"', '"src":"icon-512.png"', '"type":"image/png"']) {
	if (!manifest.includes(needle)) fail(`manifest missing PNG icon ${needle}`);
}
console.log(failures ? `${failures} failure(s)` : 'check-site: all pass');
process.exit(failures ? 1 : 0);
