// Installed by codegraphV install -t pi (managed file).
// codegraphV removes this file on `uninstall -t pi`. Copy it elsewhere first if you customize it.
// The hooks are advisory-only: they never block a tool, they only add a one-line hint.
/**
 * codegraphV hooks for Pi (Brian's harness).
 *
 * Faithful Pi port of the two Claude Code hooks wired in ~/.claude/settings.json:
 *   1. UserPromptSubmit -> `codegraphV prompt-hook`
 *      Injects one line naming an indexed symbol and the codegraphV_explore call
 *      that answers it, but only when the prompt names a definition as code
 *      (`name()` or `snake_case`). Implemented via `before_agent_start`.
 *   2. PreToolUse -> `codegraphV guard-hook`
 *      Steers searches/listings over indexed files toward codegraphV_explore
 *      until the agent asked codegraphV this session. Implemented via
 *      `tool_call` (translate Pi tool -> Claude event JSON, run the binary)
 *      plus `tool_result` (deliver the hint alongside the result).
 *      13 Dec 2026 update (Nasri's order): lajush `run`/`run_batch` MCP
 *      tools are mapped to Bash the same way, so a search via lajush run
 *      is steered too — previously it bypassed the guard entirely.
 *
 * LOAD-BEARING, same contract as the Claude hooks: never break the run.
 * Every failure path (no binary, bad payload, no index, timeout, bad JSON)
 * fails OPEN: the tool runs as if the hook had stayed silent.
 * The binaries themselves never deny anything: guard-hook 0.0.15 only ever
 * returns `{"hookSpecificOutput":{"hookEventName":"PreToolUse",
 * "additionalContext":"<one-line hint>"}}` or silence (verified black-box,
 * 13 Dec 2026: 0 occurrences of `permissionDecision`/`deny` in 21 tests).
 * So this extension does NOT block by default either: the hint is prepended
 * to the tool result, exactly as Claude's additionalContext reaches the
 * model after the tool runs. Blocking is available only as an explicit
 * opt-in (`CODEGRAPHV_PI_GUARD_BLOCK=1`), and is NOT the default.
 *
 * Session state: the guard binary tracks "codegraphV was asked" per
 * session in $TMPDIR/codegraphV-guard/<session_id>.log. This extension
 * passes Pi's session id (ctx.sessionManager.getSessionId(), proven to
 * return a real UUID in --print --no-session mode) so lookups recorded
 * in one Pi run silence later greps for the same token in that run.
 * Each `pi --print` invocation is a fresh session, as in Claude.
 *
 * ADVISORY ONLY, NOT ENFORCEMENT (Brian review, 13 Dec 2026): the guard
 * never denies; this extension only delivers its hint. One temporal
 * limitation to know: for a settings edit/write, the hint ("ask the user
 * first") is prepended to the tool result AFTER the edit has executed,
 * so it cannot stop the change — it can only make the model notice it
 * on the next turn. In unattended --print mode there is no interactive
 * approval opportunity. `CODEGRAPHV_PI_GUARD_BLOCK=1` switches the
 * extension to a stricter Pi policy (block the tool, return the hint as
 * its result); that is a Pi policy choice, not Claude compatibility.
 *
 * Timeouts mirror the Claude wiring: guard 10 s (binary self-limits to
 * 5 s), prompt-hook 5 s (binary self-limits to 2 s).
 * Logging: one JSON line per firing to ~/.pi/agent/codegraphv-hooks.log
 * (event, tool, fired, sizes only — never prompt text or file contents).
 * The extension never reads stdin and never prompts (print mode cannot
 * prompt); it only spawns the hook binaries with an explicit input string.
 *
 * Install: copy to ~/.pi/agent/extensions/codegraphv-hooks.ts (global
 * auto-discovery). Test: `pi -e ./codegraphv-hooks.ts --print ...`.
 */

import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { spawnSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { homedir } from "node:os";
import { basename, dirname, join } from "node:path";

const BIN = process.env.CODEGRAPHV_BIN ?? "__CODEGRAPHV_BIN__";
const GUARD_TIMEOUT_MS = 10_000;
const PROMPT_TIMEOUT_MS = 5_000;
const LOG_FILE = join(homedir(), ".pi", "agent", "codegraphv-hooks.log");
/** Opt-in only. Default (off) = hint, never block — faithful to guard-hook. */
const BLOCK = process.env.CODEGRAPHV_PI_GUARD_BLOCK === "1";

/** Pi session id for this run; captured at session_start, lazily otherwise. */
let sessionId: string | null = null;
/** Guard hints waiting to be delivered with their tool's result. */
const pendingHints = new Map<string, string>();

function logEvent(entry: Record<string, unknown>): void {
	try {
		appendFileSync(LOG_FILE, JSON.stringify({ ts: new Date().toISOString(), ...entry }) + "\n");
	} catch {
		// Logging must never break the run.
	}
}

/**
 * Run one hook binary with `input` on stdin. Returns stdout trimmed, or
 * null when silent / failed / timed out. Never throws. A nonzero exit
 * status or signal termination is a failure (fail open), even when stdout
 * contains text — the hook's contract is exit 0 with output, or silence.
 */
export function runHook(args: string[], input: string, timeoutMs: number): string | null {
	try {
		const result = spawnSync(BIN, args, {
			input,
			timeout: timeoutMs,
			encoding: "utf8",
			maxBuffer: 4 * 1024 * 1024,
			env: process.env,
		});
		if (result.error || result.status !== 0 || result.signal || typeof result.stdout !== "string") {
			logEvent({ event: "hook-error", hook: args[0], reason: result.error?.message ?? (result.signal ? `signal ${result.signal}` : `exit ${result.status}`) });
			return null;
		}
		const out = result.stdout.trim();
		return out === "" ? null : out;
	} catch {
		return null;
	}
}

function guardSessionId(ctx: any): string {
	if (sessionId) return sessionId;
	try {
		const id = ctx?.sessionManager?.getSessionId?.();
		if (typeof id === "string" && id) {
			sessionId = id;
			return id;
		}
	} catch {
		// Fall through to the per-process fallback.
	}
	sessionId = `pi-${process.pid}-${Date.now()}`;
	return sessionId;
}

function cwdOf(ctx: any): string {
	try {
		const cwd = ctx?.cwd;
		if (typeof cwd === "string" && cwd) return cwd;
	} catch {
		// Fall through.
	}
	return process.cwd();
}

type ClaudeTool = { tool: string; input: Record<string, unknown> };

/**
 * Normalize a Pi tool path exactly the way Pi resolves it
 * (dist/utils/paths.js: normalizePath + resolvePath): unicode spaces to
 * plain spaces, ONE leading `@` stripped (the @-mention convention),
 * `~` / `~/` expanded to the home directory, `file://` URLs converted,
 * then resolved against `cwd` so relative paths are judged absolutely.
 * Without this, `@~/.claude/settings.json`, `~/.claude/settings.json`
 * and a relative `.claude/settings.json` would all slip past the
 * settings-file filter below.
 */
export function normalizePiPath(p: string, cwd: string): string {
	let out = p.replace(/[\u00A0\u1680\u2000-\u200B\u202F\u205F\u3000]/g, " ");
	if (out.startsWith("@")) out = out.slice(1);
	if (out === "~") return homedir();
	if (out.startsWith("~/")) return join(homedir(), out.slice(2));
	if (out.startsWith("file://")) {
		try {
			out = new URL(out).pathname;
		} catch {
			// Keep the raw text; the guard will fail open on it.
		}
	}
	if (out.startsWith("/")) return out;
	return join(cwd, out);
}

/** Normalize Pi `edit` input to Claude's {file_path, edits:[{old_string,new_string}]}. */
export function normalizeEdits(input: any): Array<{ old_string: string; new_string: string }> {
	let edits: any = input?.edits;
	if (typeof edits === "string") {
		try {
			edits = JSON.parse(edits);
		} catch {
			edits = null;
		}
	}
	if (!Array.isArray(edits)) {
		if (edits && typeof edits === "object") edits = [edits];
		else if (typeof input?.oldText === "string" || typeof input?.newText === "string") {
			edits = [{ oldText: input.oldText ?? "", newText: input.newText ?? "" }];
		} else edits = [];
	}
	return (edits as any[])
		.filter((e) => e && typeof e === "object")
		.map((e) => ({ old_string: String(e.oldText ?? e.old_string ?? ""), new_string: String(e.newText ?? e.new_string ?? "") }));
}

/**
 * Translate a Pi tool call to the Claude event the guard-hook understands.
 * Returns null for tools the guard never inspects (read, ls, codemode,
 * tool_search, MCP tools other than codegraphV and lajush): sending them
 * would only burn a subprocess spawn for a guaranteed silent answer.
 * lajush run/run_batch execute shell commands, so they map to Bash the
 * same way Pi's own bash tool does (added 13 Dec 2026, Nasri's order:
 * a search via lajush run must not bypass the guard).
 * `cwd` is the run's working directory; file paths are normalized
 * against it (see normalizePiPath) before any filtering.
 */
export function toClaudeTool(toolName: string, input: any, cwd: string): ClaudeTool | null {
	const inp: Record<string, unknown> = input && typeof input === "object" ? input : {};
	switch (toolName) {
		case "bash": {
			if (typeof inp.command !== "string" || !inp.command) return null;
			return { tool: "Bash", input: { command: inp.command } };
		}
		case "mcp__lajush__run": {
			if (typeof inp.command !== "string" || !inp.command) return null;
			return { tool: "Bash", input: { command: inp.command } };
		}
		case "mcp__lajush__run_batch": {
			const cmds = Array.isArray(inp.commands) ? (inp.commands as unknown[]).filter((c): c is string => typeof c === "string" && !!c) : [];
			if (cmds.length === 0) return null;
			// One Bash event carrying every command, so the guard inspects
			// each of them for indexed-symbol searches.
			return { tool: "Bash", input: { command: cmds.join("\n") } };
		}
		case "grep": {
			if (typeof inp.pattern !== "string" || !inp.pattern) return null;
			const out: Record<string, unknown> = { pattern: inp.pattern, path: typeof inp.path === "string" ? inp.path : "." };
			if (typeof inp.glob === "string" && inp.glob) out.glob = inp.glob;
			return { tool: "Grep", input: out };
		}
		case "find": {
			if (typeof inp.pattern !== "string" || !inp.pattern) return null;
			return { tool: "Glob", input: { pattern: inp.pattern, path: typeof inp.path === "string" ? inp.path : "." } };
		}
		case "edit": {
			// The guard only ever acts on Claude settings files; anything else
			// returns Ok inside the binary, so pre-filter here to save a spawn.
			// Paths are normalized first (see normalizePiPath): a raw
			// `@~/.claude/settings.json` must not slip past this check.
			const raw = typeof inp.path === "string" ? inp.path : "";
			const p = raw ? normalizePiPath(raw, cwd) : "";
			const base = basename(p);
			if ((base === "settings.json" || base === "settings.local.json") && basename(dirname(p)) === ".claude") {
				return { tool: "Edit", input: { file_path: p, edits: normalizeEdits(inp) } };
			}
			return null;
		}
		case "write": {
			const raw = typeof inp.path === "string" ? inp.path : "";
			const p = raw ? normalizePiPath(raw, cwd) : "";
			const base = basename(p);
			if ((base === "settings.json" || base === "settings.local.json") && basename(dirname(p)) === ".claude") {
				return { tool: "Write", input: { file_path: p, content: typeof inp.content === "string" ? inp.content : "" } };
			}
			return null;
		}
		default: {
			// MCP lookups: the guard records them so later searches stay silent.
			// Only codegraphV tools matter to it; nested codemode calls surface
			// as their own tool_call events, so codemode itself needs nothing.
			if (toolName.startsWith("mcp__codegraphV__")) {
				return { tool: toolName, input: inp };
			}
			return null;
		}
	}
}

export default function (pi: ExtensionAPI) {
	pi.on("session_start", async (_event, ctx) => {
		// Reset lifecycle state FIRST: a failed id retrieval must never
		// retain the previous session's identity (Brian review, 13 Dec 2026).
		pendingHints.clear();
		sessionId = null;
		try {
			const id = (ctx as any)?.sessionManager?.getSessionId?.();
			if (typeof id === "string" && id) sessionId = id;
		} catch {
			// Lazy fallback in guardSessionId() covers this.
		}
		logEvent({ event: "session_start", sessionId });
	});

	// -- prompt-hook equivalent: once per run, for the user's prompt only. --
	pi.on("before_agent_start", async (event, ctx) => {
		try {
			if ((event as any)?.messageType !== "user") return;
			const prompt = (event as any)?.prompt;
			if (typeof prompt !== "string" || !prompt) return;
			const out = runHook(["prompt-hook"], JSON.stringify({ prompt, cwd: cwdOf(ctx) }), PROMPT_TIMEOUT_MS);
			logEvent({ event: "prompt-hook", sessionId, fired: !!out, promptChars: prompt.length, hintChars: out?.length ?? 0 });
			if (!out) return;
			return {
				message: {
					customType: "codegraphv-prompt-hook",
					content: out,
					display: false,
				},
			};
		} catch {
			// Fail open: a broken prompt hook must never break the run.
			return;
		}
	});

	// -- guard-hook equivalent: consult the binary before the tool runs. --
	pi.on("tool_call", async (event, ctx) => {
		try {
			const toolName = (event as any)?.toolName;
			const input = (event as any)?.input;
			if (typeof toolName !== "string") return;
			const mapped = toClaudeTool(toolName, input, cwdOf(ctx));
			if (!mapped) return;
			const payload = JSON.stringify({
				session_id: guardSessionId(ctx),
				cwd: cwdOf(ctx),
				hook_event_name: "PreToolUse",
				tool_name: mapped.tool,
				tool_input: mapped.input,
			});
			const out = runHook(["guard-hook"], payload, GUARD_TIMEOUT_MS);
			logEvent({
				event: "guard-hook",
				sessionId,
				tool: mapped.tool,
				piTool: toolName,
				fired: !!out,
				hintChars: out?.length ?? 0,
			});
			if (!out) return;
			let hint: unknown = null;
			try {
				hint = JSON.parse(out)?.hookSpecificOutput?.additionalContext ?? null;
			} catch {
				hint = null;
			}
			if (typeof hint !== "string" || !hint) return;
			if (BLOCK) {
				// Opt-in only: block the tool and return the hint as its result.
				return { block: true, reason: hint };
			}
			// Default, faithful to the guard: let the tool run; deliver the
			// hint with its result (Claude's additionalContext equivalent).
			const id = (event as any)?.toolCallId;
			if (typeof id === "string" && id) pendingHints.set(id, hint);
		} catch {
			// Fail open.
			return;
		}
	});

	pi.on("tool_result", async (event) => {
		try {
			const id = (event as any)?.toolCallId;
			if (typeof id !== "string") return;
			const hint = pendingHints.get(id);
			if (!hint) return;
			pendingHints.delete(id);
			logEvent({ event: "guard-hint-delivered", sessionId, tool: (event as any)?.toolName, hintChars: hint.length });
			const content = (event as any)?.content;
			if (Array.isArray(content)) {
				return { content: [{ type: "text", text: hint }, ...content] };
			}
			if (typeof content === "string") {
				return { content: `${hint}\n\n${content}` };
			}
			return { content: [{ type: "text", text: hint }] };
		} catch {
			return;
		}
	});
}
