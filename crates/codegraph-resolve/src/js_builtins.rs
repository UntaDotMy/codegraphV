//! JS/TS runtime names — port of `src/resolution/js-builtins.ts`.

use std::collections::HashSet;
use std::sync::LazyLock;

pub static JS_BUILT_INS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    ["console", "window", "document", "global", "process", "Promise", "Array", "Object", "String", "Number", "Boolean", "Date", "Math", "JSON", "RegExp", "Error", "Map", "Set", "WeakMap", "WeakSet", "setTimeout", "setInterval", "clearTimeout", "clearInterval", "fetch", "require", "module", "exports", "__dirname", "__filename"].into_iter().collect()
});

/// The browser host's own objects: a member call on one is a DOM call, not a project method.
pub static JS_HOST_GLOBALS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    ["window", "globalThis", "global", "document", "localStorage", "sessionStorage", "location", "history", "navigator", "self"]
        .into_iter()
        .collect()
});

/// `window.<member>(...)` calls the host itself, unless the project hung an object on `window`.
pub static JS_WINDOW_MEMBERS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    ["open", "close", "postMessage", "alert", "confirm", "prompt", "focus", "blur", "print", "scroll", "scrollTo", "scrollBy", "getComputedStyle", "matchMedia", "requestAnimationFrame", "cancelAnimationFrame", "setTimeout", "setInterval", "clearTimeout", "clearInterval", "addEventListener", "removeEventListener", "dispatchEvent", "getSelection", "fetch"]
        .into_iter()
        .collect()
});

/// The standard globals a script reaches by name in every JavaScript runtime it commonly runs on:
/// ECMAScript's own (`parseInt`, `Uint8Array`, `Proxy`), the web platform's that browsers, Node,
/// Deno and workers share (`Response`, `URL`, `TextEncoder`, `structuredClone`), plus the
/// browser's common constructors and functions. A call or `new` of one in an ES module that
/// neither declares nor imports the name is the global (upstream 6e03cda6, their #3238).
pub static JS_STANDARD_GLOBALS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    [
        // ECMAScript.
        "AggregateError", "Array", "ArrayBuffer", "Atomics", "BigInt", "BigInt64Array", "BigUint64Array",
        "Boolean", "DataView", "Date", "decodeURI", "decodeURIComponent", "encodeURI", "encodeURIComponent",
        "Error", "escape", "eval", "EvalError", "FinalizationRegistry", "Float32Array", "Float64Array",
        "Function", "Int8Array", "Int16Array", "Int32Array", "Intl", "isFinite", "isNaN", "Iterator", "JSON",
        "Map", "Math", "Number", "Object", "parseFloat", "parseInt", "Promise", "Proxy", "RangeError",
        "ReferenceError", "Reflect", "RegExp", "Set", "SharedArrayBuffer", "String", "Symbol", "SyntaxError",
        "TypeError", "Uint8Array", "Uint8ClampedArray", "Uint16Array", "Uint32Array", "unescape", "URIError",
        "WeakMap", "WeakRef", "WeakSet",
        // The web platform, as browsers, Node, Deno and workers all have it.
        "AbortController", "AbortSignal", "atob", "Blob", "BroadcastChannel", "btoa",
        "ByteLengthQueuingStrategy", "clearInterval", "clearTimeout", "CompressionStream",
        "CountQueuingStrategy", "CustomEvent", "DecompressionStream", "DOMException", "Event", "EventTarget",
        "fetch", "File", "FormData", "Headers", "MessageChannel", "MessageEvent", "MessagePort",
        "queueMicrotask", "ReadableStream", "Request", "Response", "setInterval", "setTimeout",
        "structuredClone", "TextDecoder", "TextDecoderStream", "TextEncoder", "TextEncoderStream",
        "TransformStream", "URL", "URLSearchParams", "WebAssembly", "WebSocket", "WritableStream",
        // The browser's.
        "alert", "cancelAnimationFrame", "ClipboardItem", "confirm", "DOMParser", "FileReader", "getComputedStyle",
        "Image", "IntersectionObserver", "matchMedia", "MutationObserver", "prompt", "requestAnimationFrame",
        "requestIdleCallback", "ResizeObserver", "Worker", "XMLHttpRequest", "XMLSerializer",
    ]
    .into_iter()
    .collect()
});

pub static JS_BUILTIN_METHODS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    ["at", "concat", "copyWithin", "entries", "every", "fill", "filter", "find", "findIndex", "findLast", "findLastIndex", "flat", "flatMap", "forEach", "includes", "indexOf", "join", "keys", "lastIndexOf", "map", "pop", "push", "reduce", "reduceRight", "reverse", "shift", "slice", "some", "sort", "splice", "toReversed", "toSorted", "toSpliced", "unshift", "values", "with", "subarray", "get", "set", "has", "add", "delete", "clear", "charAt", "charCodeAt", "codePointAt", "endsWith", "localeCompare", "match", "matchAll", "normalize", "padEnd", "padStart", "repeat", "replace", "replaceAll", "search", "split", "startsWith", "substring", "substr", "toLowerCase", "toUpperCase", "toLocaleLowerCase", "toLocaleUpperCase", "trim", "trimStart", "trimEnd", "trimLeft", "trimRight", "toString", "toLocaleString", "valueOf", "then", "catch", "finally", "call", "apply", "bind", "addEventListener", "removeEventListener", "dispatchEvent", "on", "once", "off", "emit", "addListener", "removeListener", "removeAllListeners", "prependListener", "prependOnceListener", "listeners", "rawListeners", "listenerCount", "eventNames", "setMaxListeners", "getMaxListeners", "next", "return", "throw", "drop", "take", "toArray", "text", "json", "arrayBuffer", "blob", "formData"].into_iter().collect()
});

pub static JS_ARRAY_METHODS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    ["at", "concat", "copyWithin", "entries", "every", "fill", "filter", "find", "findIndex", "findLast", "findLastIndex", "flat", "flatMap", "forEach", "includes", "indexOf", "join", "keys", "lastIndexOf", "map", "pop", "push", "reduce", "reduceRight", "reverse", "shift", "slice", "some", "sort", "splice", "toReversed", "toSorted", "toSpliced", "unshift", "values", "with", "toString", "toLocaleString", "valueOf", "hasOwnProperty", "isPrototypeOf", "propertyIsEnumerable"].into_iter().collect()
});

pub static TS_PRIMITIVE_TYPES: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    ["string", "number", "boolean", "bigint", "symbol", "void", "undefined", "null", "never", "unknown", "any", "object"].into_iter().collect()
});
