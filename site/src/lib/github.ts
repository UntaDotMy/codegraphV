import { facts } from './site-facts';

/** @param n: raw star count to shorten for display. */
function format(n: number): string {
	if (n >= 1000) {
		const k = n / 1000;
		const rounded = k >= 10 ? Math.round(k) : Math.round(k * 10) / 10;
		return `${String(rounded).replace(/\.0$/, '')}k`;
	}
	return String(n);
}

/** @param fallback: label used when the build-time fetch fails. */
async function fetchStars(fallback: string): Promise<string> {
	try {
		const controller = new AbortController();
		const timeout = setTimeout(() => controller.abort(), 3000);
		const api = facts.repo.replace('github.com/', 'api.github.com/repos/');
		const res = await fetch(api, {
			headers: { Accept: 'application/vnd.github+json', 'User-Agent': 'codegraphV-site' },
			signal: controller.signal,
		});
		clearTimeout(timeout);
		if (!res.ok) return fallback;
		const data = (await res.json()) as { stargazers_count?: number };
		return typeof data.stargazers_count === 'number' ? format(data.stargazers_count) : fallback;
	} catch {
		return fallback;
	}
}

let cached: Promise<string> | null = null;

/** @param fallback: label used offline; result is memoized per build. */
export function getStarsLabel(fallback = '0'): Promise<string> {
	cached ??= fetchStars(fallback);
	return cached;
}
