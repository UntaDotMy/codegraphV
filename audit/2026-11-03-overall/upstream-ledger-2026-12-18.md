# Ledger triage jurang upstream codegraphV — 18 Disember 2026

## Skop dan verdict

- Upstream: `colbymchenry/codegraph`, HEAD `6b9839fe13e6`, release semasa v1.6.7 `1dd70eb2f998`.
- Baseline parity: v1.6.2 `6560052a6f85`.
- codegraphV: `UntaDotMy/codegraphV`, main `71d88a6fd287`.
- Jurang penuh selepas v1.6.2 hingga HEAD: **842 commit**.
- Delta release v1.6.3–v1.6.7 sahaja: **733 commit**; baki **109 commit** ialah Unreleased selepas v1.6.7.
- Verdict: **HOLD** untuk dakwaan parity v1.6.7. Sebab: 13 `bug present`, 3 `partly`, 51 `pending`, 356 `unchecked`.
- Lubang terbesar: 409 commit awal segmen 1.6.3 (3–29 Okt 2026) tiada baris dalam ledger lama; 345 daripadanya kekal `unchecked` selepas semakan petikan.
- Upstream tidak dipasang dan tidak dijalankan. Semua bacaan melalui GitHub API helper, laluan bermula `/`.
- Kemas kini 19 Disember 2026: slice port `0dddc9ae` (minified JS stall) dalam PR draft #287; CI exact-head `74fe2d39` hijau penuh, deep-test artifact dan GT canonical lulus (R0.7262 P0.7993 C0.7632 exact872/1170); baris 178 ditanda `fixed` dalam slice ini dan berkuat kuasa apabila PR digabung ke main.

## Kiraan skrip

- Sumber kiraan: `gh_api.py list /repos/colbymchenry/codegraph/commits?sha=6b9839fe...&per_page=100`, `list /repos/colbymchenry/codegraph/tags?per_page=100`, `get /repos/UntaDotMy/codegraphV/contents/audit/2026-11-03-overall/upstream-ledger.md?ref=71d88a6...`, `list /repos/UntaDotMy/codegraphV/commits?sha=71d88a6...&per_page=100` (2,667 commit).
- Semakan silang skrip: indeks v1.6.2 dalam senarai commit HEAD ialah 842, jadi commit selepasnya tepat 842.
- Jenis subjek 842 commit: `fix` 630, `feat` 103, `perf` 29, `merge` 20, `docs` 19, `test` 25, `chore` 6, `release` 5, `ci` 3, `refactor` 1, `build` 1.

| Segmen | Jumlah | bug present | pending | not applicable | fixed | partly | unchecked |
|---|---:|---:|---:|---:|---:|---:|---:|
| 1.6.3 | 552 | 0 | 2 | 49 | 156 | 0 | 345 |
| 1.6.4 | 85 | 6 | 11 | 10 | 55 | 0 | 3 |
| 1.6.5 | 25 | 3 | 3 | 3 | 14 | 1 | 1 |
| 1.6.6 | 59 | 4 | 10 | 29 | 12 | 1 | 3 |
| 1.6.7 | 12 | 0 | 4 | 4 | 1 | 1 | 2 |
| Unreleased | 109 | 0 | 21 | 83 | 3 | 0 | 2 |
| **Jumlah** | **842** | **13** | **51** | **178** | **241** | **3** | **356** |

## Kaedah klasifikasi dan had bukti

- `bug present`: bentuk upstream telah dihasilkan semula dalam triage ledger 10 Dis 2026, atau `likely present` daripada bacaan kod; tiada petikan pembaikan dalam sejarah main codegraphV selepas itu.
- `partly`: sebahagian kes upstream lulus, sebahagian gagal, dalam triage 10 Dis 2026; tiada petikan pembaikan selepas itu.
- `pending`: ciri atau perubahan upstream belum disemak kewujudannya, termasuk `missing`, `open` dan `to evaluate` dalam ledger lama.
- `fixed`: ledger lama kata `fixed`/`ported`/`already-native`/`handled differently`/`not affected`, atau SHA upstream dipetik dalam mesej commit main codegraphV (bukti `dipetik:<sha>@<tarikh>` dalam lampiran).
- `not applicable`: dokumentasi, release, test, merge, atau pemindahan extraction/resolution TypeScript upstream ke kernel Rust upstream; codegraphV sudah native Rust. Kelas berasaskan subjek sahaja bersifat sementara kerana subjek `kernel` boleh menyembunyikan pembaikan tingkah laku.
- `unchecked`: tiada baris ledger dan tiada petikan pembaikan; bukan bukti bug wujud dan bukan bukti bug tiada.
- Had: petikan SHA dalam commit main ialah bukti kerja port telah digabung, bukan bukti ujian kes upstream lulus semula pada main `71d88a6`. Tiga petikan berkonteks negatif (`32140c90`, `45ea6801`, `092e6cf8`: revert atau belum diport) tidak dikira `fixed`.
- Had: status triage 10 Dis 2026 tidak dihasilkan semula dalam lane ini; yang berubah hanyalah status yang dipetik oleh commit main selepas triage, terutamanya gelombang port 10–11 Dis 2026.
- Perubahan berbanding triage 263 commit: `bug present` 74 menjadi 11 yang belum dipetik, ditambah 3 `likely present` menjadi jumlah P1 14; `pending` 44 menjadi 43 belum dipetik; `unchecked` 19 menjadi 9 belum dipetik; `partly` 6 menjadi 3 belum dipetik.

## Keutamaan

- P1: 13 commit `bug present`.
- P2: 54 commit: 3 `partly`, 42 `pending` bukan kernel, 9 `unchecked` daripada triage 263.
- P3: 356 commit: 347 `unchecked` tanpa baris ledger dan 9 `pending` kernel.
- P4: 418 commit `fixed` atau `not applicable`; tiada tindakan port.

### P1 — bug present, ikut urutan segmen

- `454f9ad3` (1.6.6, 2026-11-29): fix(extraction): skip linked git worktrees where git does not list the files
- `9d798f01` (1.6.6, 2026-11-29): fix(resolution): a TS parameter typed by its function's declared type calls that type's method
- `6fcc19ba` (1.6.6, 2026-11-29): fix(resolution): a TS/JS local holding a DOM value reached in more than one step calls no project method
- `5c902e3e` (1.6.6, 2026-11-29): fix(resolution): a TS local a member call fills in takes the type the member returns
- `9e729910` (1.6.5, 2026-11-26): fix(cli): take the index lock before replacing the database
- `66d42a56` (1.6.5, 2026-11-23): fix(go): a chain broken after its `.`s that starts with new(T) or a literal has the type it returns (#3455) (#3467)
- `50587b1f` (1.6.5, 2026-11-23): fix(go): a local given a chain that starts with new(T) or a literal has the type the chain returns (#3447) (#3454)
- `9f0ed704` (1.6.4, 2026-11-19): fix(dart): index classes with Dart 3.13 primary constructors, on a newer grammar (#3406)
- `c4ecf345` (1.6.4, 2026-11-18): fix(mcp): OpenCode's instructions name the tools the way OpenCode lists them (#3403)
- `19f906a7` (1.6.4, 2026-11-18): fix(js): a variable holding a required module's call result is not the module (#3378)
- `619b5a62` (1.6.4, 2026-11-18): fix(cli): callers, callees and impact warn when a file's lines changed since the last index (#3344)
- `8184f026` (1.6.4, 2026-11-18): fix(ts): a local's call result and an interface's property decide its method, not a guess (#3371)
- `96abf099` (1.6.4, 2026-11-18): fix(daemon): a daemon exits once the project it serves is gone (#3356)

### P2 — tumpuan bernama

- `ec32c76c`: MCP `callers`/`callees` `offset` paging tiada dalam codegraphV (`missing` dalam ledger lama).
- `07136dd4`: carian medan objek `default export` dan objek dihantar ke panggilan belum dijumpai (`partly`).
- `d1679fea`: status fail tertinggal kerana saiz hanya sebahagian setara (`partly`).
- `241ff6d7`: `<script>` dalam ungkapan, rentetan atau komen Svelte/Astro (`partly`).
  Pembetulan native Astro ini mengehadkan imbasan markup kepada kandungan selepas
  pagar frontmatter yang dikenali: rentetan bertag dalam frontmatter tidak mewujudkan
  definisi hantu atau menyembunyikan pautan komponen sebenar. Kedudukan sumber asal
  dikekalkan. Status masih `partly` kerana bentuk dalam markup dan Svelte berada di
  luar skop pembetulan ini. Lihat [pemisahan frontmatter dan templat Astro](https://docs.astro.build/en/basics/astro-components/).
- Empat commit explore `337a41f5`, `05a8d23c`, `a3d7c167`, `4b6a11a1`: perlu A/B retrieval bench sebelum port, bukan port terus.
- Sembilan `unchecked` triage: `e4cc9662`, `98d722a4`, `d5f883cb`, `6c5366d5`, `07cdb0a4`, `22865d0f`, `3959757c`, `30468615`, `b3b52a80`.
- Skop `pending` terbesar: kernel 9, mcp 6, explore 4, resolution 3, graph 3, prompt-hook 3, gate 2, regression 2.

### P3 — unchecked tanpa baris ledger, ikut skop

- cpp 59, go 39, sync 22, rust 21, ts 19, resolution 16, dart 16, js,ts 15, react 11, explore 10, c,cpp 8, react-router 8, extraction 6, pascal 6, python 6.
- Cadangan kelompok slice: C++ dahulu (59), kemudian Go (39), JS/TS/TS (34), Rust (21), sync (22), resolution (17), Dart (16). Setiap kelompok: port kes ujian upstream dahulu, ukur ground truth, kemudian baiki.
- 25 commit terbaharu selepas triage 10 Dis 2026 (10–13 Dis): 21 skop `kernel` atau seni bina kernel kelas `not applicable` sementara, 2 `perf(resolution)` kelas `unchecked` (`74971b9c`, `b9f685d8`), 1 `test` kelas `not applicable`, 1 `feat(resolution)` opt-in kernel kelas `pending`.

## Cadangan urutan kerja

1. Tutup P1 13 commit dalam slice kecil mengikut keluarga: TS/JS receiver typing (5), Go chain-head locals (2), drift warning CLI (1), Dart 3.13 (1), worktree extraction (1), daemon/index-lock/OpenCode instructions (3 `likely present`).
2. Tutup P2 bernama: `offset` paging, medan carian objek, status fail saiz, SFC script, kemudian A/B explore.
3. Semak 347 `unchecked` P3 mengikut skop di atas; jangan dakwa parity 1.6.3 sebelum kelompok C++/Go/JS-TS selesai disemak.
4. Pantau Unreleased 109 commit; jangan kejar HEAD sebelum delta release 733 commit turun ke P1 0 dan P2 bernama selesai.
5. Kemas kini ledger ini setiap gelombang port: status hanya naik ke `fixed` dengan petikan commit main dan bukti ujian, bukan subjek commit sahaja.

## Lampiran — 842 commit

| # | Commit | Segmen | Kelas | Keutamaan | Subjek upstream | Bukti |
|---:|---|---|---|---|---|---|
| 1 | `6b9839fe` | Unreleased | not applicable | P4 | feat(kernel): the name matcher's shared predicates in the native kernel, second half (#3791) | rule:subject/scope |
| 2 | `5d600332` | Unreleased | not applicable | P4 | feat(kernel): Rust's module system in the native kernel, part one (the leaves) (#3790) | rule:subject/scope |
| 3 | `8f74bea3` | Unreleased | not applicable | P4 | feat(kernel): the supertypes a Dart, Swift, Objective-C or Scala type's declarations name, in the native kernel (#3789) | rule:subject/scope |
| 4 | `c9c56429` | Unreleased | not applicable | P4 | feat(kernel): JavaScript's case-insensitive matching for non-ASCII characters and back references (#3788) | rule:subject/scope |
| 5 | `f8a1f579` | Unreleased | not applicable | P4 | feat(kernel): a Ruby class's ancestry, its mixins and the class method it answers, in the native kernel (#3786) | rule:subject/scope |
| 6 | `115a1d29` | Unreleased | not applicable | P4 | feat(kernel): the supertypes a class's head names, in the native kernel (#3785) | rule:subject/scope |
| 7 | `dea33e16` | Unreleased | not applicable | P4 | feat(kernel): whether a call or a Go name is written bare, in the native kernel (#3784) | rule:subject/scope |
| 8 | `cde2544c` | Unreleased | not applicable | P4 | feat(kernel): Go's type positions in the native kernel (goTypePositionTarget) (#3781) | rule:subject/scope |
| 9 | `223011b5` | Unreleased | not applicable | P4 | feat(kernel): Go's scopes in the native kernel (#3780) | rule:subject/scope |
| 10 | `74971b9c` | Unreleased | unchecked | P3 | perf(resolution): a Go name's scopes are found without reading every scope of the name (#3779) | rule:tiada-baris-ledger |
| 11 | `15ed6a1e` | Unreleased | not applicable | P4 | perf(kernel): the regex layer reads a text as ASCII once, not on every search (#3778) | rule:subject/scope |
| 12 | `97a13fa6` | Unreleased | pending | P2 | feat(resolution): the kernel's resolution route is opt-in until a language resolves wholly in it (#3777) | rule:feat-belum-disemak |
| 13 | `9eb93750` | Unreleased | not applicable | P4 | fix(kernel): the route keeps a large file's working set instead of asking for it on every call (#3775) | rule:subject/scope |
| 14 | `c0d1192d` | Unreleased | not applicable | P4 | feat(kernel): the rest of the import resolver in the native kernel (#3771) | rule:subject/scope |
| 15 | `bf5a8692` | Unreleased | not applicable | P4 | feat(kernel): Pascal's scope rules in the native kernel (pascal-scope.ts) (#3770) | rule:subject/scope |
| 16 | `b01ce556` | Unreleased | not applicable | P4 | feat(kernel): the seam gates in the native kernel (type parameters, override parameters, Python overloads, Swift type visibility) (#3769) | rule:subject/scope |
| 17 | `b9f685d8` | Unreleased | unchecked | P3 | perf(resolution): a call through an object literal reads its holder once (#3766) | rule:tiada-baris-ledger |
| 18 | `0d630fcf` | Unreleased | not applicable | P4 | test(kernel): the Rust scopes test file holds every piece of its module broken one at a time (#3762) | rule:subject/scope |
| 19 | `2cd3e703` | Unreleased | not applicable | P4 | feat(kernel): Dart's local scopes in the native kernel (dart-local-scope.ts) (#3758) | rule:subject/scope |
| 20 | `84455659` | Unreleased | not applicable | P4 | feat(kernel): resolveViaImport in the native kernel (#3757) | rule:subject/scope |
| 21 | `bc85a0fa` | Unreleased | not applicable | P4 | test(kernel): the import-statement growth tests hold against slow measurements (#3756) | rule:subject/scope |
| 22 | `05dc91cb` | Unreleased | not applicable | P4 | feat(kernel): rust-scopes in the native kernel (Rust scopes and bindings, function against function) (#3755) | rule:subject/scope |
| 23 | `a5302260` | Unreleased | not applicable | P4 | feat(kernel): extractImportMappings and extractReExports in the native kernel (#3753) | rule:subject/scope |
| 24 | `314c237d` | Unreleased | not applicable | P4 | feat(kernel): resolveImportPath and Node's path in the native kernel (#3752) | rule:subject/scope |
| 25 | `3a4a755d` | Unreleased | not applicable | P4 | test: the module-global function-reference test gets the time Windows needs (#3751) | rule:subject/scope |
| 26 | `7354f1d3` | Unreleased | not applicable | P4 | feat(kernel): the lookup leaves of resolution in the native kernel (nodes-around, synth-utils, import-lookup, object-members, js-builtins) (#3749) | ledger263:not applicable (by subject: architecture);subject only |
| 27 | `e10a9b6f` | Unreleased | not applicable | P4 | feat(kernel): JavaScript's regular expressions and string operations in the native kernel, proven against V8 (#3748) | ledger263:not applicable (by subject: architecture);subject only |
| 28 | `930303ae` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel holds the text leaves of resolution (strip-comments, jsx-code, cpp-raw-strings) (#3747) | ledger263:not applicable (by subject: architecture);subject only |
| 29 | `f82e155e` | Unreleased | not applicable | P4 | feat(kernel): resolution in the native kernel: the context seam, the route, check mode, and three functions (#3744) | ledger263:not applicable (by subject: architecture);subject only |
| 30 | `2ece120b` | Unreleased | pending | P2 | fix(extraction): the C and C++ pre-parse rewrites read each run of macros and each line once, in both engines (#3742) | ledger263:pending;- |
| 31 | `8130bbe6` | Unreleased | pending | P3 | feat(kernel): the native Rust kernel mints the C++ methods a file's own macros define (#3739) | ledger263:pending;- |
| 32 | `192f285f` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads an Objective-C++ file itself (#3738) | ledger263:not applicable (by subject: architecture);subject only |
| 33 | `2f2b2d3a` | Unreleased | pending | P2 | test(parse-pool): wait for the pool's four workers instead of a fixed 60 ms (#3737) | ledger263:pending;- |
| 34 | `acbc4bef` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel applies ArkTS's pre-parse rewrite and reads a file's CommonJS requires itself (#3736) | ledger263:not applicable (by subject: architecture);subject only |
| 35 | `0e770def` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel applies the Objective-C pre-parse rewrites itself (#3735) | ledger263:not applicable (by subject: architecture);subject only |
| 36 | `1b62904c` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel applies the C++ pre-parse rewrites itself (#3734) | ledger263:not applicable (by subject: architecture);subject only |
| 37 | `bd86fa9a` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel applies the JavaScript pre-parse rewrite itself (#3733) | ledger263:not applicable (by subject: architecture);subject only |
| 38 | `99a77ece` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel applies the C pre-parse rewrites itself (#3732) | ledger263:not applicable (by subject: architecture);subject only |
| 39 | `d720844e` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel applies the PHP, Swift, VB.NET and COBOL pre-parse rewrites itself (#3728) | ledger263:not applicable (by subject: architecture);subject only |
| 40 | `388d224c` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel applies the Pascal pre-parse rewrite itself (#3727) | ledger263:not applicable (by subject: architecture);subject only |
| 41 | `5b588b76` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel applies the Kotlin pre-parse rewrites itself (#3726) | ledger263:not applicable (by subject: architecture);subject only |
| 42 | `726b2b4a` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel applies the TypeScript and C# pre-parse rewrites itself (#3718) | ledger263:not applicable (by subject: architecture);subject only |
| 43 | `d1ff7789` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a Razor view itself (#3717) | ledger263:not applicable (by subject: architecture);subject only |
| 44 | `7e57982f` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a Delphi form itself (#3716) | ledger263:not applicable (by subject: architecture);subject only |
| 45 | `74bb7a0c` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a Liquid template itself (#3715) | ledger263:not applicable (by subject: architecture);subject only |
| 46 | `eadd3db4` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a MyBatis mapper itself (#3714) | ledger263:not applicable (by subject: architecture);subject only |
| 47 | `ef573081` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a CFML file itself (#3713) | ledger263:not applicable (by subject: architecture);subject only |
| 48 | `d64f2a41` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads an Astro component itself (#3712) | ledger263:not applicable (by subject: architecture);subject only |
| 49 | `11b1b901` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a Vue component itself (#3711) | ledger263:not applicable (by subject: architecture);subject only |
| 50 | `72508061` | Unreleased | pending | P3 | fix(kernel): a text that is not well-formed UTF-16 is read by the TypeScript engine (#3710) | ledger263:pending;- |
| 51 | `1efcff29` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a Svelte component itself (#3707) | ledger263:not applicable (by subject: architecture);subject only |
| 52 | `2571b3d1` | Unreleased | pending | P2 | fix(resolution): the walk for an inherited method no longer rescans same-named supertypes (#3658) | ledger263:pending;- |
| 53 | `dd04af5c` | Unreleased | not applicable | P4 | test(kernel): the Defer policy keeps its test now that no language ships on it (#3657) | ledger263:not applicable (by subject: architecture);subject only |
| 54 | `a83fb15e` | Unreleased | pending | P2 | fix(erlang): the TypeScript reader's per-file memos no longer outlive one extraction (#3656) | ledger263:pending;- |
| 55 | `50b45784` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a Terraform tree with errors itself (#3655) | ledger263:not applicable (by subject: architecture);subject only |
| 56 | `29cf2109` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a VB.NET tree with errors itself (#3654) | ledger263:not applicable (by subject: architecture);subject only |
| 57 | `519142f2` | Unreleased | pending | P2 | fix(swift): the grammar's scanner no longer reads past a directive word when a NUL follows it (#3653) | ledger263:pending;- |
| 58 | `c97f6809` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a Lua and Luau tree with errors itself (#3648) | ledger263:not applicable (by subject: architecture);subject only |
| 59 | `68d6707d` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads an R tree with errors itself (#3647) | ledger263:not applicable (by subject: architecture);subject only |
| 60 | `6c5ebd0a` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a Dart tree with errors itself (#3646) | ledger263:not applicable (by subject: architecture);subject only |
| 61 | `9a043206` | Unreleased | pending | P3 | fix(kernel): Linux ARM reads a Ruby heredoc word with an accented letter as every other platform does (#3645) | ledger263:pending;- |
| 62 | `636b6a2c` | Unreleased | fixed | P4 | fix(ruby): a heredoc word of 256 characters or more no longer aborts the process (#3639) | ledger263:fixed (#101);run;dipetik:b3910133@2026-12-10 |
| 63 | `0089b1e5` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a Scala tree with errors itself (#3637) | ledger263:not applicable (by subject: architecture);subject only |
| 64 | `1358501f` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a Kotlin tree with errors itself (#3636) | ledger263:not applicable (by subject: architecture);subject only |
| 65 | `b9e28617` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a Swift tree with errors itself (#3635) | ledger263:not applicable (by subject: architecture);subject only |
| 66 | `f580bd44` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a Ruby tree with errors itself (#3628) | ledger263:not applicable (by subject: architecture);subject only |
| 67 | `0a9f9d62` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a C# tree with errors itself (#3627) | ledger263:not applicable (by subject: architecture);subject only |
| 68 | `666db0da` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a PHP tree with errors itself (#3626) | ledger263:not applicable (by subject: architecture);subject only |
| 69 | `3be2042c` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a TypeScript and JavaScript tree with errors itself (#3623) | ledger263:not applicable (by subject: architecture);subject only |
| 70 | `23a6bd8b` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a CFScript and CFQuery tree with errors itself (#3622) | ledger263:not applicable (by subject: architecture);subject only |
| 71 | `63616dbe` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a Rust tree with errors itself (#3621) | ledger263:not applicable (by subject: architecture);subject only |
| 72 | `18f9f1e8` | Unreleased | pending | P2 | test(mcp): query pool tests wait for the state, not for a fixed time (#3619) | ledger263:pending;- |
| 73 | `73cd6e48` | Unreleased | fixed | P4 | fix(rust): indexing no longer hangs on uses that start with their own name (#3611) | ledger263:fixed (#97);run;dipetik:07bbae61@2026-12-10 |
| 74 | `8ef378de` | Unreleased | pending | P3 | perf(kernel): Python, Java, Go, C, Objective-C and Pascal files are parsed once, as UTF-16 (#3606) | ledger263:pending;- |
| 75 | `a9b4c695` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads an Erlang tree with errors itself (#3605) | ledger263:not applicable (by subject: architecture);subject only |
| 76 | `e556a2d9` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a COBOL tree with errors itself (#3604) | ledger263:not applicable (by subject: architecture);subject only |
| 77 | `e1b18713` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a Nix tree with errors itself (#3603) | ledger263:not applicable (by subject: architecture);subject only |
| 78 | `ded5d955` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a Solidity tree with errors itself (#3602) | ledger263:not applicable (by subject: architecture);subject only |
| 79 | `5e125fdd` | Unreleased | pending | P3 | test(kernel): the linear-time tests time each walk against itself in parts (#3601) | ledger263:pending;- |
| 80 | `c930635a` | Unreleased | pending | P3 | test(kernel): the small-stack test allows a stack the C library reused (#3600) | ledger263:pending;- |
| 81 | `db6f38f0` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a Pascal tree with errors itself (#3599) | ledger263:not applicable (by subject: architecture);subject only |
| 82 | `b62fa251` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads an Objective-C tree with errors itself (#3597) | ledger263:not applicable (by subject: architecture);subject only |
| 83 | `44609ef6` | Unreleased | pending | P3 | feat(kernel): CFScript and CFQuery are read by the native Rust kernel by default (#3596) | ledger263:pending;- |
| 84 | `e51cc595` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a Go tree with errors itself (#3595) | ledger263:not applicable (by subject: architecture);subject only |
| 85 | `61d02f64` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a C or C++ tree with errors itself (#3594) | ledger263:not applicable (by subject: architecture);subject only |
| 86 | `9a536020` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a Java tree with errors itself (#3592) | ledger263:not applicable (by subject: architecture);subject only |
| 87 | `02187677` | Unreleased | not applicable | P4 | feat(kernel): the native Rust kernel reads a Python tree with errors itself (#3591) | ledger263:not applicable (by subject: architecture);subject only |
| 88 | `0ae1ecd9` | Unreleased | pending | P2 | feat(cfml): ColdFusion parses with tree-sitter-cfml 0.26.46 (#3588) | ledger263:pending;- |
| 89 | `2bb69fd3` | Unreleased | not applicable | P4 | fix(mcp): a server publishes that it has caught up even when Windows refuses the rename (#3586) | ledger263:not applicable;code read |
| 90 | `1e09f1e9` | Unreleased | pending | P2 | feat(mcp): a server that holds a project on its own steps aside for codegraph index (#3582) | ledger263:pending;- |
| 91 | `05d73582` | Unreleased | not applicable | P4 | feat(kernel): a CFScript and CFQuery walker in the native Rust kernel, not routed by default (#3581) | ledger263:not applicable (by subject: architecture);subject only |
| 92 | `5850714c` | Unreleased | pending | P3 | test(kernel): the Erlang backslash-path case asserts what each platform does (#3580) | ledger263:pending;- |
| 93 | `51f3d6e6` | Unreleased | pending | P2 | feat(status): an out-of-date index is offered a rebuild, and the agent asks (#3579) | ledger263:pending;- |
| 94 | `73b2cfb3` | Unreleased | pending | P2 | test(gate): Lucee's LDEV5143.cfc is one of the gate's real files (#3578) | ledger263:pending;- |
| 95 | `c24ec051` | Unreleased | not applicable | P4 | chore(extraction): bump EXTRACTION_VERSION to 31 (#3577) | ledger263:not applicable (by subject);subject only |
| 96 | `7c838508` | Unreleased | fixed | P4 | fix(cfml): queryExecute with no double quote after it no longer hangs the parser (#3576) | ledger263:bug present;run;dipetik:0dfa7383@2026-12-10 |
| 97 | `1c67da69` | Unreleased | not applicable | P4 | fix(extraction): never hand the wasm parser half of a surrogate pair (#3575) | ledger263:not applicable;code read |
| 98 | `d262f264` | Unreleased | not applicable | P4 | feat(kernel): a COBOL walker in the native Rust kernel, not routed by default (#3574) | ledger263:not applicable (by subject: architecture);subject only |
| 99 | `0f115a2e` | Unreleased | not applicable | P4 | feat(kernel): a Pascal walker in the native Rust kernel, not routed by default (#3573) | ledger263:not applicable (by subject: architecture);subject only |
| 100 | `10ac57e0` | Unreleased | not applicable | P4 | refactor(kernel): Erlang and Solidity use the shared whitespace, comment and budget helpers (#3569) | ledger263:not applicable (by subject: architecture);subject only |
| 101 | `0abcff93` | Unreleased | not applicable | P4 | feat(kernel): an Objective-C walker in the native Rust kernel, not routed by default (#3567) | ledger263:not applicable (by subject: architecture);subject only |
| 102 | `dc572c71` | Unreleased | not applicable | P4 | feat(kernel): Erlang parses in the native Rust kernel (#3566) | ledger263:not applicable (by subject: architecture);subject only |
| 103 | `0b2428ef` | Unreleased | not applicable | P4 | feat(kernel): Solidity parses in the native Rust kernel (#3565) | ledger263:not applicable (by subject: architecture);subject only |
| 104 | `1922ddc1` | Unreleased | pending | P2 | fix(regression): the gate's real projects set up on Windows (#3564) | ledger263:pending;- |
| 105 | `102871cb` | Unreleased | not applicable | P4 | feat(kernel): ArkTS parses in the native Rust kernel (#3563) | ledger263:not applicable (by subject: architecture);subject only |
| 106 | `dc0d6caa` | Unreleased | pending | P3 | fix(kernel): arena budget for nested call chains; doc comments use JavaScript whitespace (#3562) | ledger263:pending;- |
| 107 | `305cf0f4` | Unreleased | not applicable | P4 | feat(kernel): Terraform parses in the native Rust kernel (#3560) | ledger263:not applicable (by subject: architecture);subject only |
| 108 | `b6ed1a5c` | Unreleased | not applicable | P4 | feat(kernel): Visual Basic .NET parses in the native Rust kernel (#3559) | ledger263:not applicable (by subject: architecture);subject only |
| 109 | `d322a6d3` | Unreleased | not applicable | P4 | feat(kernel): Nix parses in the native Rust kernel (#3558) | ledger263:not applicable (by subject: architecture);subject only |
| 110 | `1dd70eb2` | 1.6.7 | not applicable | P4 | docs(changelog): promote [Unreleased] into [1.6.7] | ledger263:not applicable (by subject);subject only |
| 111 | `a9ca3998` | 1.6.7 | not applicable | P4 | release: 1.6.7 | ledger263:not applicable (by subject);subject only |
| 112 | `f8d7043c` | 1.6.7 | not applicable | P4 | chore(extraction): bump EXTRACTION_VERSION to 30 (#3408) | ledger263:not applicable (by subject);subject only |
| 113 | `479c9fd5` | 1.6.7 | pending | P2 | fix(graph): a walk reads the edges to what a bridge made (#3408) | ledger263:pending;- |
| 114 | `07136dd4` | 1.6.7 | partly | P2 | fix(search): a field is found in a default export, an object handed to a call and a class property (#3408) | ledger263:partly present;run |
| 115 | `b3b52a80` | 1.6.7 | unchecked | P2 | fix(search): a field of an object literal is found by its name (#3408) | ledger263:unchecked (own fixture passed; upstream's cases not run);run |
| 116 | `96ad32c5` | 1.6.7 | fixed | P4 | fix(extraction): a value cut for display keeps whole characters (#3408) | ledger263:bug present;run;dipetik:8930c7a3@2026-12-10 |
| 117 | `35cf712d` | 1.6.7 | pending | P2 | perf(graph): a breadth-first walk reads only what it can keep (#3408) | ledger263:pending;- |
| 118 | `30468615` | 1.6.7 | unchecked | P2 | fix(extraction): a documented member of an object literal is a node (#3408) | ledger263:unchecked (own fixture passed; upstream's cases not run);run |
| 119 | `f43c97e1` | 1.6.7 | not applicable | P4 | Merge pull request #3548 from colbymchenry/query-workers-read-only | ledger263:merge commit;subject only |
| 120 | `81ecf577` | 1.6.7 | pending | P2 | fix(mcp): query workers read without repairing, and a "busy" answer says if the call was running (#3286) | ledger263:pending;- |
| 121 | `5fd60891` | 1.6.7 | pending | P2 | feat(install): offer the prompt hook to Codex CLI (#3335) | ledger263:pending;- |
| 122 | `963c3abd` | 1.6.6 | not applicable | P4 | docs(changelog): promote [Unreleased] into [1.6.6] | ledger263:not applicable (by subject);subject only |
| 123 | `702bc7b0` | 1.6.6 | not applicable | P4 | release: 1.6.6 | ledger263:not applicable (by subject);subject only |
| 124 | `809ce388` | 1.6.6 | not applicable | P4 | fix(telemetry): date each user from stored proof, and count new users truthfully (#3545) | ledger263:not applicable;code read |
| 125 | `4d93b3e0` | 1.6.6 | not applicable | P4 | fix(telemetry): development builds send nothing, and the engine says whether it runs in a container (#3543) | ledger263:not applicable;code read |
| 126 | `e0145160` | 1.6.6 | not applicable | P4 | fix(telemetry): count users, not machine ids, with a rollup that works in small steps (#3542) | ledger263:not applicable;code read |
| 127 | `e7a44dda` | 1.6.6 | not applicable | P4 | Merge pull request #3540 from colbymchenry/gate-against-unfinished | ledger263:merge commit;subject only |
| 128 | `3dfa48ef` | 1.6.6 | not applicable | P4 | Merge pull request #3541 from colbymchenry/release-notes-next | ledger263:merge commit;subject only |
| 129 | `78bfdadd` | 1.6.6 | pending | P2 | fix(gate): a release that cannot finish a project is noted, not a crash | ledger263:pending;- |
| 130 | `95bae893` | 1.6.6 | not applicable | P4 | docs(changelog): highlights for the next release, and its fixes under headings | ledger263:not applicable (by subject);subject only |
| 131 | `e2f24ec4` | 1.6.6 | not applicable | P4 | Merge pull request #3529 from colbymchenry/batch-changelog-and-gate | ledger263:merge commit;subject only |
| 132 | `6c88aab1` | 1.6.6 | not applicable | P4 | Merge pull request #3538 from colbymchenry/walk-skips-linked-worktrees | ledger263:merge commit;subject only |
| 133 | `d50f358c` | 1.6.6 | not applicable | P4 | Merge pull request #3537 from colbymchenry/python-import-roots | ledger263:merge commit;subject only |
| 134 | `6de67e16` | 1.6.6 | not applicable | P4 | Merge pull request #3536 from colbymchenry/vue-jsx-reserved-attr | ledger263:merge commit;subject only |
| 135 | `4e042e2e` | 1.6.6 | not applicable | P4 | Merge pull request #3535 from colbymchenry/svelte-template-script | ledger263:merge commit;subject only |
| 136 | `38164634` | 1.6.6 | not applicable | P4 | Merge pull request #3534 from colbymchenry/objcpp-out-of-line-method | ledger263:merge commit;subject only |
| 137 | `2e204c7c` | 1.6.6 | not applicable | P4 | Merge pull request #3533 from colbymchenry/express-router-names | ledger263:merge commit;subject only |
| 138 | `1da50db4` | 1.6.6 | not applicable | P4 | Merge pull request #3532 from colbymchenry/rust-macro-fn-value | ledger263:merge commit;subject only |
| 139 | `9d2c0997` | 1.6.6 | not applicable | P4 | Merge pull request #3539 from colbymchenry/rust-outside-receiver | ledger263:merge commit;subject only |
| 140 | `f596a19f` | 1.6.6 | not applicable | P4 | Merge pull request #3531 from colbymchenry/windows-upgrade-psmodulepath | ledger263:merge commit;subject only |
| 141 | `b3b341d1` | 1.6.6 | not applicable | P4 | Merge pull request #3530 from colbymchenry/kotlin-alias-cycle | ledger263:merge commit;subject only |
| 142 | `a550b86e` | 1.6.6 | not applicable | P4 | docs(changelog): the fixes of this batch, and the one kept graph they change | ledger263:not applicable (by subject);subject only |
| 143 | `b7c57f76` | 1.6.6 | fixed | P4 | fix(resolution): match a request to a route by what the route spells | ledger263:bug present;run;dipetik:8b65648a@2026-12-10 |
| 144 | `3974d58a` | 1.6.6 | fixed | P4 | fix(javascript): read a reserved word as a JSX name | ledger263:bug present;run;dipetik:ee8c9605@2026-12-10 |
| 145 | `09eaa78d` | 1.6.6 | fixed | P4 | fix(objc): the C++ in an Objective-C++ file is read with the C++ grammar | ledger263:bug present;run;dipetik:ed95319d@2026-12-11 |
| 146 | `e0dc1758` | 1.6.6 | fixed | P4 | fix(rust): a function passed as a value inside a macro is referenced | ledger263:bug present;run;dipetik:88652a2d@2026-12-10 |
| 147 | `e7dd9d01` | 1.6.6 | fixed | P4 | fix(express): read routes from a router or an app under any name | ledger263:bug present;run;dipetik:4b06cc5d@2026-12-10 |
| 148 | `4d198948` | 1.6.6 | fixed | P4 | fix(python): honour the import roots pytest and Pyright configs declare | ledger263:bug present;run;dipetik:819135a2@2026-12-11 |
| 149 | `241ff6d7` | 1.6.6 | partly | P2 | fix(svelte,astro): a <script> inside an expression, a string or a comment is not a script block | ledger263:partly present;run |
| 150 | `e4068cf2` | 1.6.6 | fixed | P4 | fix(kotlin): an alias through a property no longer overflows the stack | ledger263:partly present;run;dipetik:119a2ae0@2026-12-11 |
| 151 | `454f9ad3` | 1.6.6 | bug present | P1 | fix(extraction): skip linked git worktrees where git does not list the files | ledger263:bug present;run |
| 152 | `295060f8` | 1.6.6 | not applicable | P4 | docs(changelog): leave the line for #3483 to the batch's changelog change | ledger263:not applicable (by subject);subject only |
| 153 | `d6e5a19c` | 1.6.6 | pending | P2 | fix(rust): leave a chain whose target is in any dependency source in the tree | ledger263:pending;- |
| 154 | `3e326491` | 1.6.6 | pending | P2 | fix(rust): leave a chain through a dependency name that leads into the project | ledger263:pending;- |
| 155 | `ade435b5` | 1.6.6 | fixed | P4 | fix(rust): a chain from an outside type's value no longer links a project namesake (#3483) | ledger263:bug present;run;dipetik:ea92c828@2026-12-10 |
| 156 | `b8383c09` | 1.6.6 | pending | P2 | fix(windows): keep a PowerShell 7 parent's modules out of Windows PowerShell | ledger263:pending;- |
| 157 | `04f25af7` | 1.6.6 | not applicable | P4 | Merge pull request #3528 from colbymchenry/changelog-3494 | ledger263:merge commit;subject only |
| 158 | `77625294` | 1.6.6 | not applicable | P4 | docs(changelog): list the index lock fix under Unreleased | ledger263:not applicable (by subject);subject only |
| 159 | `e6946249` | 1.6.6 | not applicable | P4 | Merge pull request #3496 from jonjomckay/fix/index-lock-before-database | ledger263:merge commit;subject only |
| 160 | `bf8c7267` | 1.6.6 | not applicable | P4 | Merge pull request #3526 from colbymchenry/member-value-not-a-function | ledger263:merge commit;subject only |
| 161 | `932ed66b` | 1.6.6 | fixed | P4 | fix(resolution): a member value through an untyped receiver is a function only its module names | ledger263:bug present;run;dipetik:a33c42f0@2026-12-11 |
| 162 | `a60b4120` | 1.6.6 | not applicable | P4 | Merge pull request #3518 from colbymchenry/changelog-thirteen-fixes | ledger263:merge commit;subject only |
| 163 | `e645e429` | 1.6.6 | fixed | P4 | fix(python): three receiver-typing fixes (#3525) | ledger263:bug present;run;dipetik:a6fcb23a@2026-12-11 |
| 164 | `89342bd2` | 1.6.6 | pending | P2 | test(regression): keep the engine project's graph with typed member-call results | ledger263:pending;- |
| 165 | `9d798f01` | 1.6.6 | bug present | P1 | fix(resolution): a TS parameter typed by its function's declared type calls that type's method | ledger263:bug present;run |
| 166 | `6fcc19ba` | 1.6.6 | bug present | P1 | fix(resolution): a TS/JS local holding a DOM value reached in more than one step calls no project method | ledger263:bug present;run |
| 167 | `5c902e3e` | 1.6.6 | bug present | P1 | fix(resolution): a TS local a member call fills in takes the type the member returns | ledger263:bug present;run |
| 168 | `3959757c` | 1.6.6 | unchecked | P2 | fix(resolution): a TS/JS value named like a class does not call that class's static method | ledger263:unchecked;run |
| 169 | `4bea5475` | 1.6.6 | pending | P2 | fix(daemon): bind the socket where the prompt hook accepts it under a umask of 0002 (#3523) | ledger263:pending;- |
| 170 | `41cd7759` | 1.6.6 | fixed | P4 | fix(go): a local given what a local closure returns has the type the closure writes (#3522) | ledger263:bug present;run;dipetik:d43e610a@2026-12-10 |
| 171 | `22865d0f` | 1.6.6 | unchecked | P2 | fix(indexing): a FIFO under a name CodeGraph reads is skipped, not waited on (#3521) | ledger263:unchecked;run |
| 172 | `d64820c9` | 1.6.6 | not applicable | P4 | Merge pull request #3520 from colbymchenry/ts-variance-annotations | ledger263:merge commit;subject only |
| 173 | `4b6a11a1` | 1.6.6 | pending | P2 | fix(explore): the one-symbol answer shows the project's definition and only its real uses (#3519) | ledger263:to evaluate (explore design);subject only |
| 174 | `7aabfdf0` | 1.6.6 | not applicable | P4 | docs(changelog): thirteen fixes reported by @inth3shadows | ledger263:not applicable (by subject);subject only |
| 175 | `07cdb0a4` | 1.6.6 | unchecked | P2 | fix(typescript): read variance annotations on a type parameter without a parse error | ledger263:unchecked;run |
| 176 | `3343abe3` | 1.6.6 | not applicable | P4 | Merge pull request #3517 from colbymchenry/regression-gate | ledger263:merge commit;subject only |
| 177 | `8493781d` | 1.6.6 | pending | P2 | test: a regression gate for speed, graph and answers | ledger263:pending;- |
| 178 | `0dddc9ae` | 1.6.6 | fixed | P4 | perf(js): a minified script no longer stalls the pass that links events to listeners (#3516) | ledger263:bug present (did not finish);run;port PR #287 head 74fe2d39 CI 50413714639 hijau penuh;deep-test fixture 200 fungsi >30.033s menjadi 1.038s;GT canonical R0.7262 P0.7993 C0.7632 exact872/1170 |
| 179 | `a3d7c167` | 1.6.6 | pending | P2 | fix(explore): an answer sized to named symbols never drops one of them (#3515) | ledger263:to evaluate (explore design);subject only |
| 180 | `05a8d23c` | 1.6.6 | pending | P2 | fix(explore): size an answer to the code a query names, and let a host cap it (#3514) | ledger263:to evaluate (explore design);subject only |
| 181 | `aedff9ab` | 1.6.5 | not applicable | P4 | docs(changelog): promote [Unreleased] into [1.6.5] | ledger263:not applicable (by subject);subject only |
| 182 | `688385a5` | 1.6.5 | not applicable | P4 | release: 1.6.5 (#3508) | ledger263:not applicable (by subject);subject only |
| 183 | `2ac6a591` | 1.6.5 | fixed | P4 | fix(tanstack): read the root of a code-based route tree in each form it is written (#3507) | ledger263:bug present;run;dipetik:4b06cc5d@2026-12-10 |
| 184 | `f84c70ad` | 1.6.5 | fixed | P4 | fix(objc): read a React Native extern shim as the implementation it expands to (#3506) | ledger263:bug present;run;dipetik:a2164f33@2026-12-11 |
| 185 | `03383f9d` | 1.6.5 | fixed | P4 | perf(index): a large file indexes in the time its size asks for; index files up to 4 MB (#3504) | ledger263:bug present (slow);run;dipetik:da3a8bd4@2026-12-11 |
| 186 | `d1679fea` | 1.6.5 | partly | P2 | fix(index): say which source files were left out for their size (#3503) | ledger263:partly present;run |
| 187 | `3c230869` | 1.6.5 | fixed | P4 | fix(rust): a call on a closure's parameter links the method of the type it is handed (#3497) | ledger263:bug present;run;dipetik:79b63139@2026-12-10 |
| 188 | `9e729910` | 1.6.5 | bug present | P1 | fix(cli): take the index lock before replacing the database | ledger263:likely present;code read |
| 189 | `73c6cff6` | 1.6.5 | fixed | P4 | fix(pascal): a routine whose {$ifdef} branches each open a block ends at its own end (#3478) | ledger263:bug present;run;dipetik:1c1dce67@2026-12-10 |
| 190 | `b9285eb7` | 1.6.5 | fixed | P4 | fix(pascal): an inherited call links the ancestor method it runs (#3477) | ledger263:bug present;run;dipetik:1c1dce67@2026-12-10 |
| 191 | `f4c37e4e` | 1.6.5 | fixed | P4 | fix(pascal): a bare call links what its scope declares, across a unit's overloads and exports (#3476) | ledger263:bug present;run;dipetik:1c1dce67@2026-12-10 |
| 192 | `7fbc66b7` | 1.6.5 | fixed | P4 | fix(pascal): index class and record helpers as types with methods (#3475) | ledger263:bug present;run;dipetik:1c1dce67@2026-12-10 |
| 193 | `0442e322` | 1.6.5 | fixed | P4 | fix(kotlin): a class implements the interface it delegates `by`; supertypes resolve to the type the file can see (#3474) | ledger263:bug present;run;dipetik:365ed91b@2026-12-10 |
| 194 | `8763586c` | 1.6.5 | fixed | P4 | fix(pascal): a bare call links only what its scope declares, a with subject's member first (#3471) | ledger263:bug present;run;dipetik:1c1dce67@2026-12-10 |
| 195 | `10378219` | 1.6.5 | pending | P2 | perf(resolution): start the resolver pool sooner near the gate, and in WAL whenever it starts (#3472) | ledger263:pending;- |
| 196 | `358c2734` | 1.6.5 | fixed | P4 | fix(kotlin): calls written in a bodied class's header link from the class (#3410) (#3469) | ledger263:bug present;run;dipetik:cbda51bc@2026-12-10 |
| 197 | `f5a2cd73` | 1.6.5 | fixed | P4 | fix(pascal): calls reach the overload their arguments fit; more implementations find their declarations (#3453) (#3468) | ledger263:bug present;run;dipetik:1c1dce67@2026-12-10 |
| 198 | `06803b28` | 1.6.5 | fixed | P4 | fix(pascal): show implementation bodies for declared routines (#3453) (#3458) | ledger263:bug present;run;dipetik:1c1dce67@2026-12-10 |
| 199 | `66d42a56` | 1.6.5 | bug present | P1 | fix(go): a chain broken after its `.`s that starts with new(T) or a literal has the type it returns (#3455) (#3467) | ledger263:bug present;run |
| 200 | `b550b651` | 1.6.5 | fixed | P4 | fix(go): resolve local types from multiline method chains (#3455) (#3459) | ledger263:bug present;run;dipetik:91cf886f@2026-12-11 |
| 201 | `50587b1f` | 1.6.5 | bug present | P1 | fix(go): a local given a chain that starts with new(T) or a literal has the type the chain returns (#3447) (#3454) | ledger263:bug present;run |
| 202 | `ec32c76c` | 1.6.5 | pending | P2 | feat(mcp): codegraph_callers and codegraph_callees page past limit with offset (#3449) (#3450) | ledger263:missing;code read |
| 203 | `6c5366d5` | 1.6.5 | unchecked | P2 | fix(callers): callers outside tests come before tests, so the limit never cuts them for tests (#3432) | ledger263:unchecked;run |
| 204 | `e54fad7c` | 1.6.5 | not applicable | P4 | fix(mcp): an explicit CODEGRAPH_MCP_TOOLS allowlist lists every named tool on small repos (#3463) | ledger263:not applicable;code read |
| 205 | `d8b7434d` | 1.6.5 | pending | P2 | fix(bundle): the Git Bash launcher hands node.exe a Windows path (#3464) (#3466) | ledger263:pending;- |
| 206 | `461a5d87` | 1.6.4 | not applicable | P4 | docs(changelog): promote [Unreleased] into [1.6.4] | ledger263:not applicable (by subject);subject only |
| 207 | `b4392571` | 1.6.4 | not applicable | P4 | docs(site): document what 1.6.4 adds (#3425) | ledger263:not applicable (by subject);subject only |
| 208 | `20d6e938` | 1.6.4 | not applicable | P4 | docs: the one-symbol explore answer in the README, and a command name in the 1.6.4 notes (#3426) | ledger263:not applicable (by subject);subject only |
| 209 | `ee73cec6` | 1.6.4 | not applicable | P4 | release: 1.6.4 (#3424) | ledger263:not applicable (by subject);subject only |
| 210 | `337a41f5` | 1.6.4 | pending | P2 | feat(explore): answer a one-symbol question with its definition and every use (#3407) (#3423) | ledger263:to evaluate (explore design);subject only |
| 211 | `69bbb389` | 1.6.4 | fixed | P4 | fix(kotlin): read calls named after a modifier keyword, on a newer grammar (#3419) | ledger263:unchecked (own fixture passed; upstream's cases not run);run;dipetik:40545ba3@2026-12-10 |
| 212 | `eb992b52` | 1.6.4 | pending | P2 | feat(php): work out the web root from the project's own includes when codegraph.json sets none (#3416) | ledger263:pending;- |
| 213 | `67178d8f` | 1.6.4 | pending | P2 | feat(php): link includes built from $_SERVER['DOCUMENT_ROOT'] under a codegraph.json webRoot (#3413) | ledger263:pending;- |
| 214 | `1f1bfaaf` | 1.6.4 | not applicable | P4 | chore(extraction): bump EXTRACTION_VERSION to 29 (#3411) | ledger263:not applicable (by subject);subject only |
| 215 | `9f0ed704` | 1.6.4 | bug present | P1 | fix(dart): index classes with Dart 3.13 primary constructors, on a newer grammar (#3406) | ledger263:bug present;run |
| 216 | `e879216b` | 1.6.4 | fixed | P4 | feat(frameworks): Elysia (Bun) routes, with prefixes composed across .use() mounts (#3405) | ledger263:pending;-;dipetik:a7000ae3@2026-12-11 |
| 217 | `6dea2fb5` | 1.6.4 | fixed | P4 | fix(php): the native kernel links includes built from __DIR__ or dirname(__FILE__) too | ledger263:bug present;code read;dipetik:544d4785@2026-12-11 |
| 218 | `8e38e7c3` | 1.6.4 | fixed | P4 | fix(php): an include built from __DIR__ or dirname(__FILE__) links its file | ledger263:bug present;run;dipetik:544d4785@2026-12-11 |
| 219 | `c4ecf345` | 1.6.4 | bug present | P1 | fix(mcp): OpenCode's instructions name the tools the way OpenCode lists them (#3403) | ledger263:likely present;code read |
| 220 | `532a3657` | 1.6.4 | fixed | P4 | fix(cli): affected stops at a process boundary unless asked with --cross-tier (#3402) | ledger263:bug present;run;dipetik:0bb372d7@2026-12-10 |
| 221 | `c12cf610` | 1.6.4 | fixed | P4 | fix(extraction): read declaration-only C++ .h headers as C++ (#3401) | ledger263:bug present;run;dipetik:ff69a357@2026-12-11 |
| 222 | `b66de29e` | 1.6.4 | fixed | P4 | fix(js,ts): index the functions of a default-exported object, like a Vuex store module (#3400) | ledger263:bug present;run;dipetik:4b06cc5d@2026-12-10 |
| 223 | `51747b1b` | 1.6.4 | pending | P2 | test(installer): temp folders by their real path, so the installer tests pass on macOS (#3399) | ledger263:pending;- |
| 224 | `ff5e73a5` | 1.6.4 | pending | P2 | fix(mcp): a session attaches only to a daemon that proves it runs as this user (#3396) | ledger263:pending;- |
| 225 | `101059a4` | 1.6.4 | not applicable | P4 | docs(changelog): the prompt hook entry for the daemon path, with credit | ledger263:not applicable (by subject);subject only |
| 226 | `584c03fe` | 1.6.4 | pending | P2 | fix(prompt-hook): the daemon proves it runs as this user before the hook sends a prompt | ledger263:pending;- |
| 227 | `5a8f6729` | 1.6.4 | pending | P2 | fix(prompt-hook): a daemon that can't start the explore at once says so, and the hook runs its own | ledger263:pending;- |
| 228 | `6e4fd767` | 1.6.4 | pending | P2 | feat(prompt-hook): the hook asks the project's running daemon for its explore (#3284) | ledger263:pending;- |
| 229 | `f2fad8c1` | 1.6.4 | fixed | P4 | fix(resolution): a folder's package.json main is read only for JS/TS, through a BOM, and followed by sync | ledger263:bug present;run;dipetik:4b06cc5d@2026-12-10 |
| 230 | `cc17b69a` | 1.6.4 | fixed | P4 | fix(extraction): a parse that never ends is cancelled, so init exits and sync can't spin (#3374) | ledger263:handled differently;run |
| 231 | `df208537` | 1.6.4 | fixed | P4 | fix(resolution): an undeclared package that is installed is the package's (#3271) | ledger263:bug present;run;dipetik:3941870c@2026-12-10 |
| 232 | `19f906a7` | 1.6.4 | bug present | P1 | fix(js): a variable holding a required module's call result is not the module (#3378) | ledger263:bug present;run |
| 233 | `5fd2d019` | 1.6.4 | fixed | P4 | fix(resolution): a relative require of a folder loads its package.json main (#2964) | ledger263:bug present;run;dipetik:4b06cc5d@2026-12-10 |
| 234 | `6e03cda6` | 1.6.4 | fixed | P4 | fix(js,ts): a standard global a module doesn't import links no other module's export (#3366) | ledger263:unchecked (own fixture passed; upstream's cases not run);run;dipetik:4b06cc5d@2026-12-10 |
| 235 | `3d27a988` | 1.6.4 | fixed | P4 | fix(tier): a call to another host's URL links none of the project's own routes (#3365) | ledger263:bug present;run;dipetik:9b91c96f@2026-12-10 |
| 236 | `b2858dd6` | 1.6.4 | fixed | P4 | fix(js): a member a required project module doesn't have links no other class's method (#3364) | ledger263:bug present;run;dipetik:4b06cc5d@2026-12-10 |
| 237 | `46450bc3` | 1.6.4 | fixed | P4 | fix(js,ts): a local declared after a comma or beside a default shadows an outer variable (#3340) | ledger263:bug present;run;dipetik:af07d080@2026-12-10 |
| 238 | `7efa65b6` | 1.6.4 | fixed | P4 | fix(swift): read Swift with tree-sitter-swift 0.7.4 (#3392) | ledger263:unchecked;run;dipetik:a84bcdda@2026-12-11 |
| 239 | `9253fea5` | 1.6.4 | fixed | P4 | fix(csharp): count a method group through a receiver as a use of the method (#3391) | ledger263:bug present;run;dipetik:3a258f4a@2026-12-11 |
| 240 | `da7089da` | 1.6.4 | fixed | P4 | fix(csharp): link calls made through ?. and !. receivers (#3387) | ledger263:bug present;run;dipetik:f56952f7@2026-12-10 |
| 241 | `dc53ff33` | 1.6.4 | fixed | P4 | fix(go): link a method called on new(T) or make(T) to T's method (#3385) | ledger263:bug present;run;dipetik:33a69bf6@2026-12-10 |
| 242 | `70decd12` | 1.6.4 | fixed | P4 | fix(csharp): match an extension method by the type its this parameter takes (#3390) | ledger263:bug present;run;dipetik:ee05e999@2026-12-11 |
| 243 | `1a161dc9` | 1.6.4 | fixed | P4 | fix(aspnet): name attribute routes the way ASP.NET Core serves them (#3389) | ledger263:bug present;run;dipetik:8886b7e2@2026-12-11 |
| 244 | `d509d2f5` | 1.6.4 | fixed | P4 | fix(csharp): link a call on what a bare method call returns (#3388) | ledger263:bug present;run;dipetik:550f6137@2026-12-10 |
| 245 | `99014e22` | 1.6.4 | fixed | P4 | fix(swift): read a type's inheritance from its own header, not a nested type's (#3339) | ledger263:unchecked (own fixture passed; upstream's cases not run);run;dipetik:2cb65014@2026-12-11 |
| 246 | `3b860721` | 1.6.4 | fixed | P4 | fix(js,ts): a call written on this never links a const, a require or a declared function (#3386) | ledger263:bug present;run;dipetik:76beb215@2026-12-10 |
| 247 | `bb0f254e` | 1.6.4 | fixed | P4 | fix(js): a constructor's prototype and static functions are its methods (#3380) | ledger263:bug present;run;dipetik:a23f17f0@2026-12-10 |
| 248 | `ddac1222` | 1.6.4 | fixed | P4 | fix(js): an emitted event links only to handlers on the same emitter (#3362) | ledger263:bug present;run;dipetik:a19c962d@2026-12-10 |
| 249 | `d2f3f07e` | 1.6.4 | fixed | P4 | fix(python): a from-import inside a function applies to that function only (#3377) | ledger263:bug present;run;dipetik:27077833@2026-12-10 |
| 250 | `6f0fa222` | 1.6.4 | fixed | P4 | fix(python): a local bound from a call is typed by what the callee returns (#3375) | ledger263:unchecked (own fixture passed; upstream's cases not run);run;dipetik:9b499fbb@2026-12-11 |
| 251 | `5969542c` | 1.6.4 | fixed | P4 | fix(python): a local built through its module or bound by with has its class (#3360) | ledger263:partly present;run;dipetik:175b6d0b@2026-12-10 |
| 252 | `195462e8` | 1.6.4 | fixed | P4 | fix(python): a call of a name the code around it binds links no module namesake (#3358) | ledger263:unchecked (own fixture passed; upstream's cases not run);run;dipetik:bc48aa9a@2026-12-11 |
| 253 | `962e8796` | 1.6.4 | fixed | P4 | fix(python): a builtin like TimeoutError no longer links a project namesake (#3357) | ledger263:bug present;run;dipetik:2ebe1edf@2026-12-10 |
| 254 | `905b1fd7` | 1.6.4 | fixed | P4 | fix(python): self.x() on an attribute no longer links another file's x (#3350) | ledger263:bug present;run;dipetik:29db4a65@2026-12-10 |
| 255 | `0ac95cb5` | 1.6.4 | fixed | P4 | fix(python): a call to an overloaded function reaches the def that runs (#3349) | ledger263:bug present;run;dipetik:02e084a0@2026-12-10 |
| 256 | `4fb11bc4` | 1.6.4 | fixed | P4 | fix(rust): a call written inside format!, assert_eq! or vec! links (#3384) | ledger263:bug present;run;dipetik:bfb86074@2026-12-10 |
| 257 | `be3a0e08` | 1.6.4 | fixed | P4 | fix(rust): a call no longer links a same-named method its name alone can't reach (#3383) | ledger263:fixed (#98);run;dipetik:a2c609f3@2026-12-10 |
| 258 | `723781d9` | 1.6.4 | fixed | P4 | fix(rust): the native kernel keeps a function passed through its path too (#3382) | ledger263:bug present;run;dipetik:9bd2b8b9@2026-12-10 |
| 259 | `b2862791` | 1.6.4 | fixed | P4 | fix(rust): a method passed as a value through its path references it | ledger263:bug present;run;dipetik:9bd2b8b9@2026-12-10 |
| 260 | `d5f883cb` | 1.6.4 | unchecked | P2 | fix(mcp): read a Rust file as a declared module only by a name Rust can declare (#3343) | ledger263:unchecked (own fixture passed; upstream's cases not run);run |
| 261 | `98d722a4` | 1.6.4 | unchecked | P2 | fix(mcp): count Rust #[cfg(test)] and tests.rs callers as tests in blast radius (#3265) | ledger263:unchecked (own fixture passed; upstream's cases not run);run |
| 262 | `1e590ea6` | 1.6.4 | fixed | P4 | fix(php): a require or include inside a function links the function to the file (#3379) | ledger263:bug present;run;dipetik:2910b63a@2026-12-10 |
| 263 | `b4be1c70` | 1.6.4 | fixed | P4 | fix(php): a $str{0} string offset no longer drops the function around it (#3368) | ledger263:unchecked (own fixture passed; upstream's cases not run);run;dipetik:d3c0cf0a@2026-12-11 |
| 264 | `7e57aa16` | 1.6.4 | fixed | P4 | fix(php): a method called in another letter case links to its declaration (#3361) | ledger263:bug present;run;dipetik:655efa93@2026-12-10 |
| 265 | `3e4d8697` | 1.6.4 | fixed | P4 | fix(kotlin): an extension on an aliased library type links from its calls (#3348) | ledger263:bug present;run;dipetik:7b6142bb@2026-12-11 |
| 266 | `bc81faa1` | 1.6.4 | fixed | P4 | fix(java): a call reaches the same-named class the calling file can see (#3347) | ledger263:unchecked (own fixture passed; upstream's cases not run);run;dipetik:6433d0b9@2026-12-11 |
| 267 | `8fb8b91d` | 1.6.4 | fixed | P4 | fix(laravel): a route's controller is the class the routes file imports (#3337) | ledger263:bug present;run;dipetik:196cccb3@2026-12-11 |
| 268 | `adad3152` | 1.6.4 | fixed | P4 | fix(php): a call on a new object, like (new Foo())->bar(), links that class's method (#3332) | ledger263:bug present;run;dipetik:3061e2c8@2026-12-10 |
| 269 | `bbaf7185` | 1.6.4 | fixed | P4 | fix(sync): a call through an imported object follows an edit to its members (#3373) | ledger263:fixed (#103);run;dipetik:c61c3ffd@2026-12-10 |
| 270 | `0ae76391` | 1.6.4 | fixed | P4 | fix(synthesis): a test's request reaches only its own app's routes (#3370) | ledger263:bug present;run;dipetik:2ec2b7f9@2026-12-10 |
| 271 | `460b4f24` | 1.6.4 | not applicable | P4 | fix(cli): a run killed by a signal names it and exits like a shell, not a silent 1 (#3363) | ledger263:not applicable (architecture);code read |
| 272 | `e4cc9662` | 1.6.4 | unchecked | P2 | fix(status): report changes to gitignored source that include brings into the index (#3359) | ledger263:unchecked;run |
| 273 | `d2facd72` | 1.6.4 | fixed | P4 | fix(js,ts): a workspaces entry outside the project no longer names a member (#3351) | ledger263:unchecked;run;dipetik:4b06cc5d@2026-12-10 |
| 274 | `619b5a62` | 1.6.4 | bug present | P1 | fix(cli): callers, callees and impact warn when a file's lines changed since the last index (#3344) | ledger263:bug present;run |
| 275 | `fd2c36b3` | 1.6.4 | fixed | P4 | fix(cli): init says when the last index run didn't finish, instead of "Already initialized" (#3336) | ledger263:handled differently;run |
| 276 | `e10d3920` | 1.6.4 | pending | P2 | fix(install): upgrade from the home folder no longer rewrites agents' user-wide setup (#3333) | ledger263:pending;- |
| 277 | `ac6149c5` | 1.6.4 | fixed | P4 | fix(js,ts): a call two fields deep from this links no property or built-in-named method (#3372) | ledger263:bug present;run;dipetik:4b06cc5d@2026-12-10 |
| 278 | `8184f026` | 1.6.4 | bug present | P1 | fix(ts): a local's call result and an interface's property decide its method, not a guess (#3371) | ledger263:bug present;run |
| 279 | `bff60e89` | 1.6.4 | fixed | P4 | fix(js,ts): a namespace handed on by name, and an export * barrel, reach the real export (#3353) | ledger263:partly present;run;dipetik:e3529c37@2026-12-10 |
| 280 | `a7fb6d89` | 1.6.4 | fixed | P4 | fix(js,ts): a bare call links the declaration in scope, in a callback block or a spread (#3352) | ledger263:bug present;run;dipetik:cf358db6@2026-12-10 |
| 281 | `34ce0f49` | 1.6.4 | fixed | P4 | fix(js,ts): this.m() and a local that shadows an import no longer link to the import (#3345) | ledger263:bug present;run;dipetik:010b281c@2026-12-10 |
| 282 | `96abf099` | 1.6.4 | bug present | P1 | fix(daemon): a daemon exits once the project it serves is gone (#3356) | ledger263:likely present (read, not run);code read |
| 283 | `70853c06` | 1.6.4 | not applicable | P4 | fix(mcp): a direct session starts its watchdog when it first does work (#3355) | ledger263:not applicable (architecture);code read |
| 284 | `21cb1699` | 1.6.4 | pending | P2 | fix(mcp): a catch-up the WAL valve stops waits before it starts again (#3354) | ledger263:pending;- |
| 285 | `7f6e4348` | 1.6.4 | pending | P2 | fix(graph): impact reads a node's edges in one unlimited query again (#3248) | ledger263:pending;- |
| 286 | `5ea5aeb9` | 1.6.4 | fixed | P4 | fix(sync): change detection no longer takes git's index lock (#3338) | ledger263:not affected (ported);code read |
| 287 | `1ddbe699` | 1.6.4 | fixed | P4 | fix(rust): a call through a module that a glob use brings in links again (#3334) | ledger263:unchecked (own fixture passed; upstream's cases not run);run;dipetik:7d55abf3@2026-12-10 |
| 288 | `ffaaf6f2` | 1.6.4 | fixed | P4 | fix(python): import time no longer links a project function named time (#3331) | ledger263:bug present;run;dipetik:b42d9a4c@2026-12-10 |
| 289 | `e2af4146` | 1.6.4 | not applicable | P4 | ci(release): wait up to 30 minutes for npm to show the packages (#3328) | ledger145:not applicable;dipetik:1be3a3e4@2026-12-10 |
| 290 | `f8b3681b` | 1.6.4 | not applicable | P4 | docs(site): document what 1.6.3 adds (#3326) | ledger145:not applicable |
| 291 | `ef4bd058` | 1.6.3 | not applicable | P4 | docs(changelog): promote [Unreleased] into [1.6.3] | ledger145:not applicable |
| 292 | `44098dec` | 1.6.3 | not applicable | P4 | docs(readme): cover what 1.6.3 adds (#3325) | ledger145:not applicable |
| 293 | `d19748fa` | 1.6.3 | not applicable | P4 | ci(release): build the macOS kernel on macos-15 (#3324) | ledger145:not applicable |
| 294 | `3212a990` | 1.6.3 | not applicable | P4 | release: 1.6.3 (#3323) | ledger145:not applicable |
| 295 | `147fe290` | 1.6.3 | pending | P2 | fix(ts): callback parameters, call results and type guards type the receiver (#3319) | ledger145:open (not ported) |
| 296 | `1f569a6a` | 1.6.3 | fixed | P4 | fix(sync): a one-off sync no longer keeps every file framework detection read (#3318) | ledger145:no action (repairs a change that never shipped) |
| 297 | `94c1c0eb` | 1.6.3 | pending | P2 | fix(sync): a sync where git shows no package manifest came or went skips the manifest walk (#3317) | ledger145:open (perf; not ported) |
| 298 | `932a7fab` | 1.6.3 | fixed | P4 | fix(ruby): a class name is the class Ruby's lookup finds, as the calling test suite loads it (#3316) | ledger145:open (not ported);dipetik:f3250232@2026-12-11 |
| 299 | `2b5adb3a` | 1.6.3 | fixed | P4 | fix(rust): a call through a Pin onto a type parameter reaches its bound's method (#3315) | ledger145:open (not ported);dipetik:7352e6e3@2026-12-10 |
| 300 | `b0779f76` | 1.6.3 | fixed | P4 | fix(php): anonymous classes, imported class names and Eloquent locals decide a call (#3314) | ledger145:partly native; open for the Eloquent locals;dipetik:d4e98350@2026-12-10 |
| 301 | `73d57959` | 1.6.3 | fixed | P4 | fix(csharp): an extension method's overload is the one its arguments fit (#3313) | ledger145:open (not ported);dipetik:606b4b3f@2026-12-10 |
| 302 | `22c11045` | 1.6.3 | fixed | P4 | perf(resolution): blank string contents by slices, not an array of characters (#3312) | ledger145:already native by construction |
| 303 | `b300ccea` | 1.6.3 | not applicable | P4 | docs(changelog): 1.6.3's notes, condensed to fit a GitHub release, with Highlights (#3307) | ledger145:not applicable |
| 304 | `9bc50cf0` | 1.6.3 | fixed | P4 | fix(release): notes too long for a GitHub release are cut with a link to the CHANGELOG (#3306) | ledger145:no action (already satisfied) |
| 305 | `329dd12f` | 1.6.3 | fixed | P4 | fix(resolution): what a walk answers doesn't depend on who asked first (#3215) | ledger145:ported (v0.0.12: TS alias walk is a memoized loop, Lua member walk an explicit step loop, Pascal alias walk an explicit DFS with no memo reads; C macro renames index headers and `#include`d sources up front, a lone source renames for itself only. `crates/codegraph-core/tests/{alias_chain_length,resolution_order_independence}.rs`; 3 of 4 chain tests and the includer-order test failed before. FIFO addition to `sync-module-config-change`: not validated, since the mkfifo case is Unix-only and was not ported or run on Windows. By reading only: native `read_file` and config fingerprints check for a regular file) |
| 306 | `01a49312` | 1.6.3 | unchecked | P3 | fix(cpp): a call through a template parameter links to each class written as its argument (#3196) | rule:tiada-baris-ledger |
| 307 | `f72c9d2e` | 1.6.3 | fixed | P4 | fix(resolution): what a resolver keeps goes when what it was read from moves (#3214) | ledger145:ported (1a5217e5);override:Implemented except the C/C++ compile-database scope (native has no `load_cpp_include_dirs` implementation);dipetik:aa3aad5e@2026-11-12 |
| 308 | `483a0988` | 1.6.3 | fixed | P4 | fix(ruby): a call on a parameter takes its class from the method's call sites (#3195) | ledger145:ported (c62ad8e7);dipetik:c62ad8e7@2026-11-12 |
| 309 | `47a9c7d6` | 1.6.3 | fixed | P4 | fix(python): whether a name is a local goes by the line reading it, not who asked first (#3194) | ledger145:ported (1a5217e5);override:Fixed; native fixture validated |
| 310 | `6aa358cc` | 1.6.3 | fixed | P4 | fix(java): a lambda or method reference reaches the overload that takes a function (#3193) | ledger145:ported (e7b90db4);dipetik:e7b90db4@2026-11-12 |
| 311 | `4e96d759` | 1.6.3 | not applicable | P4 | fix(resolution): a large run waits for its pool, so the main thread doesn't scan the project (#3192) | ledger145:runtime-specific (resolver worker pool wait; native has no resolver workers) |
| 312 | `15483713` | 1.6.3 | not applicable | P4 | perf(resolution): run the resolver workers the main thread can keep busy (#3183) | ledger145:runtime-specific (resolver worker pool sizing; native has no resolver workers) |
| 313 | `afa1e147` | 1.6.3 | not applicable | P4 | perf(resolution): resolver workers take the main thread's C++ project scans (#3182) | ledger145:runtime-specific (resolver worker pool hand-off; native has no resolver workers) |
| 314 | `59bfe6d7` | 1.6.3 | fixed | P4 | fix(kotlin): a Multiplatform import reaches what the caller compiles against (#3191) | ledger145:ported (e7b90db4);dipetik:e7b90db4@2026-11-12 |
| 315 | `41587d38` | 1.6.3 | fixed | P4 | fix(kotlin): a chain reads through a holder of its type argument (#3190) | ledger145:ported (e7b90db4);dipetik:e7b90db4@2026-11-12 |
| 316 | `c3443661` | 1.6.3 | fixed | P4 | fix(java): reading another class's constant doesn't read the file's own (#3189) | ledger145:ported (e7b90db4);dipetik:e7b90db4@2026-11-12 |
| 317 | `fab65e9d` | 1.6.3 | fixed | P4 | fix(java): what a class inherits doesn't depend on resolve order, or on a namesake (#3188) | ledger145:ported (e7b90db4);dipetik:e7b90db4@2026-11-12 |
| 318 | `be06c5e2` | 1.6.3 | fixed | P4 | fix(java): a call's arguments pick its overload, and a lambda's parameter is typed (#3187) | ledger145:ported (e7b90db4);dipetik:e7b90db4@2026-11-12 |
| 319 | `45ea6801` | 1.6.3 | fixed | P4 | fix(swift): a closure reaches the overload that takes a function, a value the other (#3186) | ledger145:ported (e7b90db4);override:Fixed; native fixture validated;petikan-negatif-tidak-kira-fixed |
| 320 | `608487e2` | 1.6.3 | fixed | P4 | fix(go): an implementer's methods must take and return the interface's types (#3185) | ledger145:ported (1a5217e5);override:Fixed; native fixture validated;dipetik:1a5217e5@2026-11-10 |
| 321 | `221d80c7` | 1.6.3 | fixed | P4 | fix(rust): a use through a module with a file per cfg reaches the item one file holds (#3184) | ledger145:ported (1a5217e5);override:Fixed; native fixture validated;dipetik:1a5217e5@2026-11-10 |
| 322 | `1f188da1` | 1.6.3 | not applicable | P4 | perf(cpp): read C and C++ text by char codes, and ask each question once (#3181) | ledger145:runtime-specific (JS string-by-char-code cost; native scans bytes) |
| 323 | `3ee59947` | 1.6.3 | not applicable | P4 | perf(db): read node rows as arrays, and a source file through one open (#3180) | ledger145:runtime-specific (node:sqlite row objects; native reads rows through rusqlite) |
| 324 | `3b37fb01` | 1.6.3 | not applicable | P4 | perf(index): start the parse workers a project needs, and let them pass a slow file (#3179) | ledger145:runtime-specific (Node parse-worker pool startup; native parses on its own thread pool) |
| 325 | `4b5cb19d` | 1.6.3 | not applicable | P4 | perf(cli): V8's new space stays at 16 MB a side, so a sync peaks where 1.6.2 did (#3178) | ledger145:runtime-specific |
| 326 | `d2e0389b` | 1.6.3 | fixed | P4 | fix(status): a widened or narrowed sparse checkout shows in status (#3177) | ledger145:ported (1a5217e5);override:Fixed; native fixtures validated |
| 327 | `5cd8a9a8` | 1.6.3 | fixed | P4 | fix(js): a file that gives an object a method itself takes no lone guess from elsewhere (#3171) | ledger145:ported (1a5217e5);override:Fixed; native fixture validated;dipetik:1a5217e5@2026-11-10 |
| 328 | `092e6cf8` | 1.6.3 | fixed | P4 | fix(csharp): type arguments and keyword types decide what a name means (#3170) | ledger145:ported (e7b90db4);override:Fixed; native fixture validated;petikan-negatif-tidak-kira-fixed |
| 329 | `e651b872` | 1.6.3 | fixed | P4 | fix(index): a sparse checkout no longer reads the files it leaves out (#3176) | ledger145:ported (1a5217e5);override:Fixed; native fixtures validated |
| 330 | `9191ab66` | 1.6.3 | fixed | P4 | fix(python): a call on an element of a collection links to the project's one method (#3175) | ledger145:ported (1a5217e5);override:Fixed; native fixture validated;dipetik:1a5217e5@2026-11-10 |
| 331 | `79c25b76` | 1.6.3 | fixed | P4 | fix(objc): a struct links the types its members are declared with (#3174) | ledger145:ported (1a5217e5);override:Fixed; native fixture validated;dipetik:1a5217e5@2026-11-10 |
| 332 | `cb1e13d8` | 1.6.3 | fixed | P4 | fix(c,cpp): a member whose type a macro renames links what the macro names (#3173) | ledger145:ported (1a5217e5);override:Fixed; native fixture validated;dipetik:1a5217e5@2026-11-10 |
| 333 | `b23c8805` | 1.6.3 | fixed | P4 | fix(c): a function that writes a macro before a block still uses the macro (#3172) | ledger145:fixed;override:Fixed; native fixture validated;dipetik:1a5217e5@2026-11-10 |
| 334 | `087de4ca` | 1.6.3 | fixed | P4 | fix(ruby): a call follows a class's real ancestors, in Ruby's order (#3169) | ledger145:fixed;override:Fixed; native fixture validated |
| 335 | `14c25e37` | 1.6.3 | fixed | P4 | fix(php): a receiver reaches the class PHP means, through its real parents and traits (#3168) | ledger145:fixed;override:Fixed; native fixture validated |
| 336 | `3bd99495` | 1.6.3 | fixed | P4 | fix(js,ts): a package import follows the page, and stops at a monorepo's own edge (#3166) | ledger145:fixed;override:Fixed; native fixture validated |
| 337 | `6473f609` | 1.6.3 | fixed | P4 | fix(flow): a Flow library's declarations are globals of the files Flow reads (#3165) | ledger145:fixed;override:Fixed; native fixture validated |
| 338 | `2393ea2f` | 1.6.3 | fixed | P4 | fix(ts): a receiver typed by a type alias calls the class the alias names (#3164) | ledger145:fixed;override:Fixed; native fixture validated |
| 339 | `206449b2` | 1.6.3 | fixed | P4 | fix(python): a dotted chain through an imported class links its last link (#3163) | ledger145:fixed;override:Fixed; native fixture validated |
| 340 | `39fc0839` | 1.6.3 | fixed | P4 | fix(js,ts): a member of a required or default-imported module is that module's export (#3162) | ledger145:fixed;override:Fixed; native fixture validated |
| 341 | `9c5cf97e` | 1.6.3 | fixed | P4 | fix(js,ts): a function inside an object literal's method is a local, not a member (#3161) | ledger145:fixed;override:Fixed; native fixture validated |
| 342 | `3ea6d235` | 1.6.3 | not applicable | P4 | fix(mcp): a quiet pool keeps one trimmed worker, so the next call stays warm (#3167) | ledger145:runtime-specific |
| 343 | `4499d007` | 1.6.3 | fixed | P4 | fix(js,ts): a declare module answers its own package, behind a real module (#3157) | ledger145:fixed;override:Fixed; native fixture validated |
| 344 | `0576044b` | 1.6.3 | fixed | P4 | fix(python): a script's import of a module beside it in a package folder links again (#3155) | ledger145:fixed;override:Fixed; native fixture validated |
| 345 | `d87ec360` | 1.6.3 | not applicable | P4 | build: the built JavaScript carries no comments (#3153) | ledger145:reference-only |
| 346 | `fe783cb0` | 1.6.3 | not applicable | P4 | fix(cli): a temp folder on a missing drive no longer hangs every command (#3152) | ledger145:runtime-specific (Node compile cache in a temp folder; native binary has no compile cache) |
| 347 | `1b0e351d` | 1.6.3 | not applicable | P4 | perf(resolution): a full index detects frameworks once, and remembers which paths are tests (#3151) | ledger145:runtime-specific (resolver workers re-detected frameworks; native resolves in one in-process resolver; is_test_path uses precompiled regexes) |
| 348 | `195faa97` | 1.6.3 | not applicable | P4 | perf(resolution): resolver workers keep their young generation to 48 MB (#3150) | ledger145:runtime-specific |
| 349 | `fc7dd0d9` | 1.6.3 | not applicable | P4 | perf(resolution): look for a JS binding only where a mention of the name could be one (#3149) | ledger145:runtime-specific (JS binding scan cost; native scan is regex-cached, no measured hotspot) |
| 350 | `d54fc43a` | 1.6.3 | not applicable | P4 | perf(resolution): a cache hit moves one entry, without touching the Map (#3148) | ledger145:runtime-specific (JS Map-based LRU; native caches are per-context maps cleared together) |
| 351 | `f76b4688` | 1.6.3 | not applicable | P4 | perf(resolution): strip comments by slices, not an array of characters (#3147) | ledger145:runtime-specific (JS char-array allocation; native strips comments over byte slices) |
| 352 | `aaba9297` | 1.6.3 | not applicable | P4 | perf(resolution): read a Rust or Java reference's line once, not once per candidate (#3146) | ledger145:runtime-specific (JS re-reads a line per candidate; native reads lines through the context's file_lines cache) |
| 353 | `d087b942` | 1.6.3 | not applicable | P4 | perf(resolution): read C++ names and receiver types with one pattern per language (#3145) | ledger145:runtime-specific (JS regex-per-call cost; native compiles each pattern once (LazyLock/Re::cached)) |
| 354 | `a0174cee` | 1.6.3 | fixed | P4 | fix(c,cpp): a struct links the types its members are declared with (#3144) | ledger145:fixed;override:Fixed; native fixture validated |
| 355 | `6ad8becc` | 1.6.3 | not applicable | P4 | perf(cli): read commands no longer load the indexing code, and start in half the time (#3143) | ledger145:runtime-specific |
| 356 | `9d3abb84` | 1.6.3 | fixed | P4 | fix(resolution): a flow carries on through a const that hands a function on (#3142) | ledger145:fixed;override:Fixed; native fixture validated |
| 357 | `0f93575c` | 1.6.3 | fixed | P4 | fix(python): a script's import of a module in a folder above it links again (#3141) | ledger145:fixed;override:Fixed; native fixture validated |
| 358 | `2008e2f3` | 1.6.3 | fixed | P4 | feat(tauri): a frontend's invoke and events link across to the Rust that answers (#3129) | ledger145:ported (1cb54071);dipetik:1cb54071@2026-11-12 |
| 359 | `97492056` | 1.6.3 | fixed | P4 | feat(razor): a view's inline script links to the JavaScript it calls (#3128) | ledger145:ported (47dc7b11);dipetik:47dc7b11@2026-11-12 |
| 360 | `84c7fbae` | 1.6.3 | fixed | P4 | feat(csharp): MediatR reaches a handler behind any interface, with no config (#3127) | ledger145:ported (052a5696);dipetik:052a5696@2026-11-12 |
| 361 | `f92bdcae` | 1.6.3 | not applicable | P4 | fix(mcp): idle query workers are recycled, so a burst's memory is given back | ledger145:runtime-specific |
| 362 | `cc863616` | 1.6.3 | fixed | P4 | fix(graph): impact stops at a safety budget and says it was truncated | ledger145:ported (1a5217e5);override:Implemented; fixture validated |
| 363 | `b6ea6179` | 1.6.3 | fixed | P4 | feat(cli): files --json marks test files, with --tests and --no-tests filters | ledger145:ported (f79c5146);dipetik:f79c5146@2026-11-12 |
| 364 | `0410b310` | 1.6.3 | fixed | P4 | fix(cli): after an upgrade, status and the reminder name only codegraph index (#3123) | ledger145:ported (43f39b7b);dipetik:43f39b7b@2026-11-12 |
| 365 | `737ee961` | 1.6.3 | fixed | P4 | feat(mcp): warn once when a project's index predates the running engine | ledger145:ported (01e446b9);dipetik:01e446b9@2026-11-12 |
| 366 | `0603ad9e` | 1.6.3 | fixed | P4 | fix(cli): sync warns about an index from an older engine, and still runs | ledger145:ported (36ab5dad);dipetik:36ab5dad@2026-11-12 |
| 367 | `446d08c2` | 1.6.3 | fixed | P4 | feat(nextjs): a route links to the proxy that runs before it (#3119) | ledger145:ported (20f89270);dipetik:20f89270@2026-11-12 |
| 368 | `a2870563` | 1.6.3 | fixed | P4 | feat(drupal): services, plugin definitions and #[Hook] methods are part of the graph (#3118) | ledger145:ported (a6b8205b);dipetik:a6b8205b@2026-11-12 |
| 369 | `d494e432` | 1.6.3 | fixed | P4 | fix(graph): a path search keeps one predecessor per node, so it stays linear | ledger145:already-native |
| 370 | `c0b49062` | 1.6.3 | fixed | P4 | fix(python): a class-name call doesn't follow a base imported from outside the project (#3115) | ledger145:fixed;override:Fixed; native fixtures validated |
| 371 | `61e16218` | 1.6.3 | fixed | P4 | feat(installer): nine more agents: Bob, Droid, Windsurf, Qwen, dsh, Grok, Kimi, Qoder, Pi (#3113) | ledger145:ported (fa9b7fa8);dipetik:fa9b7fa8@2026-11-12 |
| 372 | `002dd4d5` | 1.6.3 | fixed | P4 | feat(frameworks): CodeIgniter 3 routes, and calls through what $this->load loads (#3112) | ledger145:ported (0f194253);dipetik:0f194253@2026-11-12 |
| 373 | `bea5e205` | 1.6.3 | fixed | P4 | fix(python): a class with PEP 695 type parameters reads its base list | ledger145:already-native;override:Fixed; native fixtures validated |
| 374 | `b1e6c976` | 1.6.3 | not applicable | P4 | test: move the test workspace to Vitest 4 and align the Vite toolchain | ledger145:reference-only |
| 375 | `274b43c4` | 1.6.3 | fixed | P4 | fix(python): a base imported from outside the project is not a project class of that name (#3109) | ledger145:fixed;override:Fixed; native fixtures validated |
| 376 | `17395382` | 1.6.3 | fixed | P4 | feat(sync): CODEGRAPH_SYNTH_MIN_INTERVAL_MS bounds how often live syncs rebuild the synthesized edges | ledger145:ported (d82462d8);dipetik:d82462d8@2026-11-12 |
| 377 | `fb71a9f4` | 1.6.3 | fixed | P4 | feat(init): --local-only keeps .codegraph/ out of git entirely (#3104) | ledger145:ported (b110499c);dipetik:b110499c@2026-11-12 |
| 378 | `27c904b0` | 1.6.3 | fixed | P4 | fix(python): a base list wrapped over several lines is read whole | ledger145:already-native;override:Fixed; native fixtures validated |
| 379 | `08b187aa` | 1.6.3 | fixed | P4 | feat(cli): codegraph implementations <name> lists the types that implement or extend a type | ledger145:ported (ce02331a);dipetik:ce02331a@2026-11-12 |
| 380 | `3fca009e` | 1.6.3 | fixed | P4 | fix(python): a parameterized base links its class, like class Leaf(Base[str]) | ledger145:fixed;override:Fixed; native fixtures validated |
| 381 | `9bfdd092` | 1.6.3 | fixed | P4 | feat(cli): codegraph cycles lists the files that import each other in a circle (#3099) | ledger145:ported (v0.0.12: `cycles [path] [--json]`, exit 1 on any; `crates/codegraph-cli/tests/cycles.rs` ports cli-cycles.test.ts; SCC query was already native);dipetik:d882b8a8@2026-11-16 |
| 382 | `47526d20` | 1.6.3 | fixed | P4 | feat(serve): --no-telemetry turns telemetry off for one MCP server entry | ledger145:fixed |
| 383 | `7889da66` | 1.6.3 | fixed | P4 | feat(status): show files parsed beside files found, and add --strict (#3096) | ledger145:ported (3bf4e4a6);dipetik:3bf4e4a6@2026-11-12 |
| 384 | `f4c4dae9` | 1.6.3 | fixed | P4 | feat(mcp): the server gives hosts its title and icon (#3095) | ledger145:fixed |
| 385 | `22cf7d3a` | 1.6.3 | not applicable | P4 | fix(watch): a watch callback that throws no longer ends the host's process (#3092) | ledger145:intentionally different |
| 386 | `17d5426d` | 1.6.3 | fixed | P4 | feat(files): list a project's files by the package that owns them (#3090) | ledger145:ported (dc91b346);dipetik:dc91b346@2026-11-12 |
| 387 | `cd04b21a` | 1.6.3 | fixed | P4 | fix(python): a base's type argument is no supertype, so Repo.save() is not User.save | ledger145:fixed |
| 388 | `3f66df35` | 1.6.3 | not applicable | P4 | docs: add a contributing guide and a documentation index (#3081) | ledger145:reference-only |
| 389 | `a0c6c1b1` | 1.6.3 | fixed | P4 | fix(liquid): a variable named with a hyphen is indexed under its whole name (#3080) | ledger145:fixed |
| 390 | `a3e9e760` | 1.6.3 | fixed | P4 | fix(explore): Flow reaches a named symbol a shorter route gets to first (#3079) | ledger145:ported |
| 391 | `910e9bd8` | 1.6.3 | not applicable | P4 | fix(site): agent lists include GitHub Copilot, and Codex notes its IDE extension (#3066) | ledger145:reference-only |
| 392 | `03c10ada` | 1.6.3 | not applicable | P4 | ci(site): move the site deploy off the Node 20 action runtime (#3048) | ledger145:reference-only |
| 393 | `0d7480f8` | 1.6.3 | fixed | P4 | fix(cpp): an overload chosen by arguments that call it again no longer overflows the stack | ledger145:fixed;override:Implemented; fixture validated |
| 394 | `fa03fa6b` | 1.6.3 | fixed | P4 | fix(callers): list every call site of a caller, and a function that calls itself (#3077) | ledger145:fixed |
| 395 | `59eb0d28` | 1.6.3 | fixed | P4 | fix(resolution): an import no longer lands on a same-named method of an exported object | ledger145:fixed;override:Implemented; fixture validated;dipetik:3cca0388@2026-12-10 |
| 396 | `1c40e341` | 1.6.3 | fixed | P4 | fix(mcp): a projectPath naming a file resolves through its directory | ledger145:ported |
| 397 | `5526e33d` | 1.6.3 | fixed | P4 | fix(status): recommend a re-index when package.json alone adds or drops a framework | ledger145:ported (7b2b735e);dipetik:7b2b735e@2026-11-12 |
| 398 | `063708ba` | 1.6.3 | fixed | P4 | fix(pascal): Delphi chained calls and method pointers follow declared types (#3065) | ledger145:fixed;override:Fixed; native fixture validated |
| 399 | `fd57eaaa` | 1.6.3 | fixed | P4 | fix(mcp): a tools/call whose arguments aren't an object gets invalid params, not a crash (#3071) | ledger145:ported |
| 400 | `de0a4eb3` | 1.6.3 | fixed | P4 | fix(vue): a self-closing <script /> no longer swallows the next script (#3070) | ledger145:ported |
| 401 | `cb7fb61e` | 1.6.3 | fixed | P4 | fix(docs): agent and command lists match the code; worktree warning drops init -i (#3067) | ledger145:ported (6f13550c);dipetik:6f13550c@2026-11-12 |
| 402 | `f67eafcb` | 1.6.3 | fixed | P4 | fix(search): a pasted call like leaf(entry) finds both names instead of nothing (#3069) | ledger145:ported |
| 403 | `cc179781` | 1.6.3 | fixed | P4 | fix(rust): a module a #[path] attribute loads is the module that declares it (#3064) | ledger145:fixed;override:Fixed; native fixture validated |
| 404 | `ed6b88e5` | 1.6.3 | fixed | P4 | fix(js): an export default line inside a template literal no longer names the default (#3068) | ledger145:fixed |
| 405 | `61776927` | 1.6.3 | fixed | P4 | fix(astro,svelte): a self-closing <script /> no longer swallows the next script | ledger145:ported |
| 406 | `4b0f72b7` | 1.6.3 | fixed | P4 | fix(sync): a skipped file that now indexes re-links its importers | ledger145:fixed;override:Implemented; fixture validated |
| 407 | `2d98c1b6` | 1.6.3 | fixed | P4 | fix(sync): a call left with one candidate links after a delete or a rename | ledger145:fixed;override:Implemented; fixture validated |
| 408 | `e4314919` | 1.6.3 | fixed | P4 | fix(mcp): a session whose host stops reading its output shuts down cleanly (#3060) | ledger145:fixed |
| 409 | `66449255` | 1.6.3 | fixed | P4 | fix(sync): a barrel whose re-export points elsewhere re-links its importers | ledger145:fixed;override:Implemented; fixture validated |
| 410 | `d139865f` | 1.6.3 | fixed | P4 | fix(db): processes opening an index that needs a migration all open it (#3058) | ledger145:fixed;override:Implemented; fixture validated |
| 411 | `80f6b505` | 1.6.3 | fixed | P4 | fix(sync): a tsconfig, jsconfig or go.mod change re-resolves the imports it governs | ledger145:fixed;override:Implemented; fixture validated |
| 412 | `29ce0149` | 1.6.3 | fixed | P4 | fix(lock): only one process takes over a stale write lock (#3056) | ledger145:ported |
| 413 | `bc9291af` | 1.6.3 | fixed | P4 | fix(java): a call on a value a type holds in a static field reaches the method of the field's type (#3055) | ledger145:fixed;override:Fixed; native fixture validated |
| 414 | `7021de5c` | 1.6.3 | fixed | P4 | fix(rust): calls through a type a path or a use names reach that type's own function (#3025) | ledger145:fixed;override:Fixed; native fixture validated |
| 415 | `cdfa31be` | 1.6.3 | fixed | P4 | fix(ruby): a call on an instance variable that initialize types links to its class's method (#3053) | ledger145:fixed;override:Fixed; native fixture validated |
| 416 | `6d3804cf` | 1.6.3 | fixed | P4 | fix(resolution): C, C++ and Objective-C rank as one language, and a lone candidate is judged by family (#3052) | ledger145:fixed;override:Fixed; native fixture validated |
| 417 | `19b74d10` | 1.6.3 | not applicable | P4 | fix(deps): read .gitignore rules the way git does, with ignore 7.0.14 (#3050) | ledger145:reference-only |
| 418 | `25144678` | 1.6.3 | fixed | P4 | fix(jvm): a dotted supertype names its nested type, and a Kotlin object expression is an anonymous class (#3051) | ledger145:fixed;override:Fixed; native fixture validated |
| 419 | `1941caf7` | 1.6.3 | not applicable | P4 | fix(add-lang): the extraction check finds codegraph's npm shim on Windows, and takes CODEGRAPH_BIN (#3047) | ledger145:reference-only |
| 420 | `4e7a2210` | 1.6.3 | not applicable | P4 | chore(deps): take the security fixes for devalue and postcss, drop an unused types package (#3044) | ledger145:reference-only |
| 421 | `3a4cd3bf` | 1.6.3 | fixed | P4 | fix(ruby): calls to `!`/`?` methods and calls on what `.new` made link their method (#3049) | ledger145:fixed;override:Fixed; native fixture validated |
| 422 | `b700a3ee` | 1.6.3 | fixed | P4 | fix(python): a parameter or local named like an imported module is not that module (#3046) | ledger145:fixed |
| 423 | `407ec4fb` | 1.6.3 | not applicable | P4 | chore: keep the kernel's vendored grammars out of GitHub's language stats (#3045) | ledger145:reference-only |
| 424 | `37052b18` | 1.6.3 | fixed | P4 | fix(go): a package-level var or const named in uppercase is exported (#3043) | ledger145:fixed;override:Implemented; fixture validated |
| 425 | `c12a7b6a` | 1.6.3 | fixed | P4 | fix(explore): Chinese, Japanese and Korean names reach explore, its Flow and context (#3031) | ledger145:ported |
| 426 | `9f379af7` | 1.6.3 | fixed | P4 | fix(node): every language and folder of an overloaded name shows in codegraph_node (#3030) | ledger145:fixed |
| 427 | `60b0d7a9` | 1.6.3 | fixed | P4 | fix(affected): a --filter glob matches whole names, from any folder boundary (#3029) | ledger145:fixed;override:Implemented; fixture validated |
| 428 | `3d19da2f` | 1.6.3 | fixed | P4 | fix(spring): a route links the method it annotates, including a package-private one (#3009) | ledger145:fixed |
| 429 | `8e854d11` | 1.6.3 | fixed | P4 | fix(js,ts): a function exported as exports["name"] is a symbol named after its export (#3032) | ledger145:fixed |
| 430 | `a38a1ec0` | 1.6.3 | fixed | P4 | fix(paths): a folder named like ..generated is inside the project, not outside it (#3028) | ledger145:fixed |
| 431 | `f1da755a` | 1.6.3 | fixed | P4 | fix(resolution): calls on the browser's own objects link no project method (#3026) | ledger145:fixed |
| 432 | `38dc3741` | 1.6.3 | fixed | P4 | fix(lookup): a qualified symbol query names its scope whole (#3024) | ledger145:ported |
| 433 | `787eafbf` | 1.6.3 | fixed | P4 | fix(jvm): a call through an import reaches the Java or Kotlin class it names (#3023) | ledger145:fixed;override:Implemented; fixture validated |
| 434 | `57dc7ae4` | 1.6.3 | fixed | P4 | fix(search): path: and name: filters find their matches at any limit (#3018) | ledger145:ported |
| 435 | `8bd55fa7` | 1.6.3 | fixed | P4 | fix(frameworks): a component's same-folder preference compares whole folders (#3020) | rule:tiada-baris-ledger;dipetik:0484c272@2026-10-30 |
| 436 | `da1f2638` | 1.6.3 | unchecked | P3 | fix(index): a repeat full index keeps the name words of files it didn't change (#3017) | rule:tiada-baris-ledger |
| 437 | `4955eac9` | 1.6.3 | unchecked | P3 | fix(rust): use bindings follow Rust's scopes, and module paths walk the crate's modules (#3014) | rule:tiada-baris-ledger |
| 438 | `e7c9ffd0` | 1.6.3 | unchecked | P3 | fix(security): an MCP session no longer opens a sensitive folder as its default project (#3012) | rule:tiada-baris-ledger |
| 439 | `86c85cff` | 1.6.3 | unchecked | P3 | fix(kotlin): a call on an imported type reaches that package's class when two share a name | rule:tiada-baris-ledger |
| 440 | `40f58517` | 1.6.3 | unchecked | P3 | fix(kotlin): a call on an outside type reaches the project's extension on it | rule:tiada-baris-ledger |
| 441 | `13f983db` | 1.6.3 | unchecked | P3 | fix(kotlin): a private property, and the members of a private class, stay in their file | rule:tiada-baris-ledger |
| 442 | `01e0ac3a` | 1.6.3 | unchecked | P3 | fix(kotlin): a call through a property or a receiver chain resolves on its declared type | rule:tiada-baris-ledger |
| 443 | `77ee3484` | 1.6.3 | unchecked | P3 | fix(aliases): a paths wildcard no longer matches an import that leaves nothing for its * (#2969) | rule:tiada-baris-ledger |
| 444 | `7973df0d` | 1.6.3 | unchecked | P3 | fix(java): a call resolves on its receiver's declared type, and a library type gets no guess | rule:tiada-baris-ledger |
| 445 | `72f398af` | 1.6.3 | unchecked | P3 | fix(index): a video named .ts counts as skipped, so a full index isn't PARTIAL (#2943) | rule:tiada-baris-ledger |
| 446 | `55948436` | 1.6.3 | unchecked | P3 | fix(go): a call on a value bound from a call or a conversion reaches its type's method (#2961) | rule:tiada-baris-ledger |
| 447 | `3f8e8b0f` | 1.6.3 | unchecked | P3 | fix(rust): a module-path call links the function its module declares | rule:tiada-baris-ledger |
| 448 | `69cddc01` | 1.6.3 | not applicable | P4 | docs(changelog): credit the earlier pull requests for three unreleased fixes (#2956) | rule:subject/scope;dipetik:0484c272@2026-10-30 |
| 449 | `25776014` | 1.6.3 | unchecked | P3 | fix(resolution): a call on the caller's own class reaches that class's member, or what it inherits | rule:tiada-baris-ledger |
| 450 | `760e31f2` | 1.6.3 | unchecked | P3 | fix(install): install.ps1 resolves the latest release without GitHub's rate-limited API (#2939) | rule:tiada-baris-ledger |
| 451 | `6162d872` | 1.6.3 | fixed | P4 | fix(watcher): a deleted link target no longer pins a CPU core on Windows (#2938) | rule:tiada-baris-ledger;dipetik:0484c272@2026-10-30 |
| 452 | `31ec9082` | 1.6.3 | unchecked | P3 | fix(sync): a long-running session picks up a framework added while it runs (#2941) | rule:tiada-baris-ledger |
| 453 | `7cceba52` | 1.6.3 | unchecked | P3 | fix(resolution): library calls on untyped Python, Scala and Java values stay unlinked | rule:tiada-baris-ledger |
| 454 | `45a29b46` | 1.6.3 | unchecked | P3 | fix(worktree): a linked worktree is recognized however Windows spells its path (#2937) | rule:tiada-baris-ledger |
| 455 | `475e56b2` | 1.6.3 | unchecked | P3 | fix(cli): read commands and the prompt hook open the index read-only (#2936) | rule:tiada-baris-ledger |
| 456 | `cbd9817f` | 1.6.3 | unchecked | P3 | fix(extraction): a damaged C #if group no longer turns into functions named `if` | rule:tiada-baris-ledger |
| 457 | `c3069670` | 1.6.3 | unchecked | P3 | fix(cfnptr): a C function-pointer table links only to C and C++ functions | rule:tiada-baris-ledger |
| 458 | `1cb4aab9` | 1.6.3 | unchecked | P3 | fix(status): a project below its repository root sees its uncommitted changes (#2932) | rule:tiada-baris-ledger |
| 459 | `0174f804` | 1.6.3 | fixed | P4 | perf(resolution): read a bare JS/TS call's local binding once per match — graph byte-identical | rule:tiada-baris-ledger;dipetik:0484c272@2026-10-30 |
| 460 | `2afee00c` | 1.6.3 | unchecked | P3 | fix(viewer): a file with % in its name opens as itself (#2933) | rule:tiada-baris-ledger |
| 461 | `983c4df3` | 1.6.3 | unchecked | P3 | fix(index): a deleted file git still lists is skipped, not reported as unreadable (#2928) | rule:tiada-baris-ledger |
| 462 | `f93e89a8` | 1.6.3 | unchecked | P3 | fix(paths): a project at a Windows drive root indexes its files (#2931) | rule:tiada-baris-ledger |
| 463 | `01873666` | 1.6.3 | unchecked | P3 | fix(cli): codegraph status opens the index read-only, and says when a rebuild is running | rule:tiada-baris-ledger |
| 464 | `5e0c42cb` | 1.6.3 | unchecked | P3 | fix(security): the sensitive-folder guard refuses links, case variants and \?\ paths (#2929) | rule:tiada-baris-ledger |
| 465 | `7ff2841e` | 1.6.3 | unchecked | P3 | fix(resolution): ties that decide a link break by code unit, not the host's locale | rule:tiada-baris-ledger |
| 466 | `4eb8c2a5` | 1.6.3 | fixed | P4 | perf(synthesis): line numbers from a newline index, not a split per match | rule:tiada-baris-ledger;dipetik:0484c272@2026-10-30 |
| 467 | `0b194448` | 1.6.3 | unchecked | P3 | fix(resolution): a call a method hands on to another object no longer links back to it | rule:tiada-baris-ledger |
| 468 | `b6379e6d` | 1.6.3 | unchecked | P3 | fix(scala): an Outer.Inner(...) call reaches the Scala case class or object it builds | rule:tiada-baris-ledger |
| 469 | `81559dcc` | 1.6.3 | fixed | P4 | fix(resolution): a call reaches the caller's own copy of a duplicated module | rule:tiada-baris-ledger;dipetik:0484c272@2026-10-30 |
| 470 | `69af19ac` | 1.6.3 | fixed | P4 | fix(build): building from source with bun finishes instead of starting itself over | rule:tiada-baris-ledger;dipetik:937a233f@2026-10-24 |
| 471 | `4c572e07` | 1.6.3 | fixed | P4 | fix(play): a Class.method reference reaches a member of the class it names | rule:tiada-baris-ledger;dipetik:36a096fd@2026-10-25 |
| 472 | `cde4cd74` | 1.6.3 | fixed | P4 | fix(resolution): a lone same-file definition scores as a strong match | rule:tiada-baris-ledger;dipetik:d2268f7b@2026-10-24 |
| 473 | `0b238452` | 1.6.3 | fixed | P4 | fix(mcp): explore's maxFiles text gives the real default, not 12 | rule:tiada-baris-ledger;dipetik:1977a1e1@2026-10-25 |
| 474 | `de2b80e9` | 1.6.3 | fixed | P4 | fix(mcp): a project opened for projectPath is released on its own idle deadline | rule:tiada-baris-ledger;dipetik:e095ccfa@2026-10-25 |
| 475 | `3a93f57a` | 1.6.3 | fixed | P4 | fix(java): a record is indexed as a class, with its components' fields and accessors | rule:tiada-baris-ledger;dipetik:1f34413b@2026-10-25 |
| 476 | `a565f215` | 1.6.3 | fixed | P4 | fix(viewer): saved trails stay inside the project when a folder or trail file is a link | rule:tiada-baris-ledger;dipetik:9a128a99@2026-10-25 |
| 477 | `37509214` | 1.6.3 | not applicable | P4 | test(resolution): calls on nested receivers keep their evidence and guess no target | rule:subject/scope |
| 478 | `d02a88d0` | 1.6.3 | fixed | P4 | fix(java,csharp): a call on a new object reaches the class the file imports, not a namesake (#2864) | rule:tiada-baris-ledger;dipetik:693ff04a@2026-10-25 |
| 479 | `43a4f5b9` | 1.6.3 | fixed | P4 | fix(graph): the type hierarchy returns a type's subtypes, not only its ancestors | rule:tiada-baris-ledger;dipetik:361c72a2@2026-10-25 |
| 480 | `a278c2ee` | 1.6.3 | fixed | P4 | fix(scope): a folder git ignores matches only itself, not every folder with its name (#2858) | rule:tiada-baris-ledger;dipetik:b5c5633c@2026-10-25 |
| 481 | `44adef82` | 1.6.3 | unchecked | P3 | fix(erlang): a comment in an argument list no longer counts as an argument | rule:tiada-baris-ledger |
| 482 | `90c5dc6f` | 1.6.3 | fixed | P4 | fix(extraction): a Go method carries the exportedness of its name | rule:tiada-baris-ledger;dipetik:7e81e6e1@2026-10-25 |
| 483 | `8f8f04b7` | 1.6.3 | unchecked | P3 | fix(java,ts): a parameterized supertype links its type, like implements Store<String> | rule:tiada-baris-ledger |
| 484 | `428b3c48` | 1.6.3 | fixed | P4 | fix(js,ts): a nested function takes calls to a name the file imports from a package | rule:tiada-baris-ledger;dipetik:16a85808@2026-10-25 |
| 485 | `0d46dba0` | 1.6.3 | fixed | P4 | fix(js,ts): a call on a new C() receiver resolves through C | rule:tiada-baris-ledger;dipetik:8a495efd@2026-10-24 |
| 486 | `16f2d357` | 1.6.3 | fixed | P4 | fix(go): a project package named like a standard-library package is not the standard library | rule:tiada-baris-ledger;dipetik:b22c8bc0@2026-10-25 |
| 487 | `449eefa7` | 1.6.3 | fixed | P4 | fix(js,ts): a call on an element of a class field reaches the element's type | rule:tiada-baris-ledger;dipetik:1fe52c1b@2026-10-25 |
| 488 | `5c5bfd40` | 1.6.3 | fixed | P4 | fix(php): a namespace alias matches whatever case it is written in | rule:tiada-baris-ledger;dipetik:1739b3ad@2026-10-25 |
| 489 | `33dc2ae7` | 1.6.3 | unchecked | P3 | fix(viewer): the routes list's limit counts routes, not one route's calls | rule:tiada-baris-ledger |
| 490 | `2def0a6d` | 1.6.3 | not applicable | P4 | test(kernel): skip the kernel-only suites when CODEGRAPH_KERNEL=0 | rule:subject/scope |
| 491 | `679c4e09` | 1.6.3 | not applicable | P4 | test(windows): the windowsHide guard reads quoted and computed keys, and named options | rule:subject/scope |
| 492 | `9c4794d6` | 1.6.3 | fixed | P4 | fix(rust): a call keeps its whole receiver chain, and links through method calls in it (#2846) | rule:tiada-baris-ledger;dipetik:1aac3645@2026-10-25 |
| 493 | `865ddf4a` | 1.6.3 | unchecked | P3 | fix(library): indexFiles keeps other writers out until its files are stored (#2845) | rule:tiada-baris-ledger |
| 494 | `23eb3929` | 1.6.3 | fixed | P4 | fix(ts): a re-export's import node keeps export type * as the file writes it (#2844) | rule:tiada-baris-ledger;dipetik:21755a1a@2026-10-25 |
| 495 | `d8338275` | 1.6.3 | fixed | P4 | perf(resolution): skip receiver typing for JS/TS calls of a method no node is named (#2840) | rule:tiada-baris-ledger;dipetik:2c7171f9@2026-10-25 |
| 496 | `6500a378` | 1.6.3 | unchecked | P3 | fix(cfml): a <cfquery> or <cfscript> block that fails to parse no longer flags the file (#2843) | rule:tiada-baris-ledger |
| 497 | `ef05970b` | 1.6.3 | not applicable | P4 | test(daemon): the OS process lookup tests pass on a loaded Windows machine (#2842) | rule:subject/scope |
| 498 | `f406fe00` | 1.6.3 | unchecked | P3 | fix(cfml): createObject("component", path) links its component, and .init() on it (#2841) | rule:tiada-baris-ledger |
| 499 | `d90f6abe` | 1.6.3 | unchecked | P3 | fix(cfml): <cfinclude template> and cfinclude() link the code to the file they include (#2838) | rule:tiada-baris-ledger |
| 500 | `cf3e6bc5` | 1.6.3 | fixed | P4 | fix(ts): a type-only re-export like export type * from './types' now parses (#2837) | rule:tiada-baris-ledger;dipetik:62813b85@2026-10-25 |
| 501 | `51c4124d` | 1.6.3 | unchecked | P3 | fix(cfml): a dotted extends finds its component when a test suite mirrors its path (#2835) | rule:tiada-baris-ledger |
| 502 | `16a8e77c` | 1.6.3 | fixed | P4 | fix(ruby): a call reaches the class method or the instance method its receiver calls (#2834) | rule:tiada-baris-ledger;dipetik:c5a724bc@2026-10-25 |
| 503 | `f7820b58` | 1.6.3 | fixed | P4 | fix(dart): calls to a private name in another part of the same library link again (#2832) | rule:tiada-baris-ledger;dipetik:09444d97@2026-10-25 |
| 504 | `8fdc8a1e` | 1.6.3 | fixed | P4 | fix(rust): calls on field chains, struct literals and outside-type paths link by type (#2831) | rule:tiada-baris-ledger;dipetik:ce820e0c@2026-10-25 |
| 505 | `dcb985f1` | 1.6.3 | fixed | P4 | fix(ruby): a call on a namespaced class links its caller to the class and its method (#2827) | rule:tiada-baris-ledger;dipetik:b04b3b2e@2026-10-25 |
| 506 | `5b47bc49` | 1.6.3 | fixed | P4 | fix(js,ts): .tsx and .jsx classes link their overrides as .ts and .js classes do (#2828) | rule:tiada-baris-ledger;dipetik:da60c8b4@2026-10-25 |
| 507 | `58eb57a3` | 1.6.3 | fixed | P4 | fix(nuxt): navigateTo('/x') links to the page it opens, as router.push does (#2826) | rule:tiada-baris-ledger;dipetik:2c40d79f@2026-10-25 |
| 508 | `9ee6718a` | 1.6.3 | fixed | P4 | fix(vue): a <script lang="tsx"> block is read with the TSX grammar (#2824) | rule:tiada-baris-ledger;dipetik:d943f574@2026-10-25 |
| 509 | `013b91c1` | 1.6.3 | fixed | P4 | fix(js,ts): a named class expression is a class with its own members (#2825) | rule:tiada-baris-ledger;dipetik:f25362be@2026-10-25 |
| 510 | `23a80a84` | 1.6.3 | fixed | P4 | fix(python): a from-import of a module with no dot in its name links the module's file (#2823) | rule:tiada-baris-ledger;dipetik:d2268f7b@2026-10-24 |
| 511 | `628f69e2` | 1.6.3 | fixed | P4 | fix(kotlin): repository().pending() links the method of the type repository() declares (#2822) | rule:tiada-baris-ledger;dipetik:4df9807f@2026-10-24 |
| 512 | `d5fc1fbb` | 1.6.3 | fixed | P4 | fix(python): calls like reg.get() on a typed local or parameter reach the class's method (#2821) | rule:tiada-baris-ledger;dipetik:58be0c75@2026-10-24 |
| 513 | `e32021f6` | 1.6.3 | fixed | P4 | fix(java,kotlin,csharp,scala): an overload links only the overrides with its parameters (#2820) | rule:tiada-baris-ledger;dipetik:08dc8cd2@2026-10-24 |
| 514 | `3f58e343` | 1.6.3 | unchecked | P3 | fix(cli): index no longer blocks on a daemon lock naming a process that isn't CodeGraph (#2819) | rule:tiada-baris-ledger |
| 515 | `b8c3c032` | 1.6.3 | unchecked | P3 | fix(bundle): bundle Node 24.22.1, the October security release, and verify the download (#2817) | rule:tiada-baris-ledger |
| 516 | `df1cd1e1` | 1.6.3 | unchecked | P3 | fix(pascal): Delphi units with re-published properties and similar syntax parse whole (#2816) | rule:tiada-baris-ledger |
| 517 | `ab92c90a` | 1.6.3 | fixed | P4 | fix(js,ts): a super.method() call links to the method of the class's parent (#2818) | rule:tiada-baris-ledger;dipetik:20137ded@2026-10-24 |
| 518 | `53f72fec` | 1.6.3 | fixed | P4 | fix(liquid): variables declared with {% capture %} are indexed, as assigned ones are (#2814) | rule:tiada-baris-ledger;dipetik:0df3ffb7@2026-10-25 |
| 519 | `68fcf2f1` | 1.6.3 | fixed | P4 | fix(js,ts): static and instance methods override only their own kind (#2813) | rule:tiada-baris-ledger;dipetik:ca2c8c3a@2026-10-24 |
| 520 | `efb091ec` | 1.6.3 | fixed | P4 | fix(liquid): editor-saved Shopify JSON and {% sections %} groups link their sections (#2812) | rule:tiada-baris-ledger;dipetik:0df3ffb7@2026-10-25 |
| 521 | `08478eea` | 1.6.3 | fixed | P4 | fix(js,ts): a receiver declared outside the calling function goes by its declared type (#2811) | rule:tiada-baris-ledger;dipetik:62310a9f@2026-10-24 |
| 522 | `f3fdba29` | 1.6.3 | unchecked | P3 | fix(pascal): calls inside nested Delphi routines are indexed, each under its routine (#2810) | rule:tiada-baris-ledger |
| 523 | `80c36800` | 1.6.3 | unchecked | P3 | fix(extraction): drop the extractVariables hook, which the core never called (#2809) | rule:tiada-baris-ledger |
| 524 | `9ed79c6c` | 1.6.3 | unchecked | P3 | fix(add-lang): check-grammar fails a grammar that crashes or hangs its process (#2808) | rule:tiada-baris-ledger |
| 525 | `c4dbc126` | 1.6.3 | unchecked | P3 | fix(bundle): bundle Node 24.21.0 so Windows commands no longer abort as they exit (#2806) | rule:tiada-baris-ledger |
| 526 | `89cd08fa` | 1.6.3 | unchecked | P3 | fix(explore): a long query, like a pasted log, answers in seconds on a large index (#2804) | rule:tiada-baris-ledger |
| 527 | `7b50ca83` | 1.6.3 | unchecked | P3 | fix(pascal): Delphi calls to compiler intrinsics and plain data no longer link namesakes (#2803) | rule:tiada-baris-ledger |
| 528 | `d82a4adc` | 1.6.3 | fixed | P4 | fix(js,ts): a call or new in a parameter's default value is the function's call (#2802) | rule:tiada-baris-ledger;dipetik:0cc3192c@2026-10-24 |
| 529 | `5d81d292` | 1.6.3 | fixed | P4 | fix(js,ts): a call or new never lands on an interface or a type alias (#2801) | rule:tiada-baris-ledger;dipetik:0cc3192c@2026-10-24 |
| 530 | `e8ddc4e2` | 1.6.3 | fixed | P4 | fix(js,ts): imports of a repo's own packages follow their package.json entries (#2799) | rule:tiada-baris-ledger;dipetik:b64a0dc0@2026-10-24 |
| 531 | `c1744e7e` | 1.6.3 | unchecked | P3 | fix(prompt-hook): desktop reminders and other sessions' messages no longer drive the hook (#2798) | rule:tiada-baris-ledger |
| 532 | `407efb1c` | 1.6.3 | unchecked | P3 | fix(pascal): Delphi calls written without parentheses link to the routine (#2797) | rule:tiada-baris-ledger |
| 533 | `63ca5681` | 1.6.3 | unchecked | P3 | fix(db): a database SQLite can't open is reported as that, not as a Node version problem (#2796) | rule:tiada-baris-ledger |
| 534 | `1040d09f` | 1.6.3 | unchecked | P3 | fix(mcp): a daemon that never answers no longer stalls a new session for minutes (#2795) | rule:tiada-baris-ledger |
| 535 | `8073637d` | 1.6.3 | unchecked | P3 | fix(db): reopening an interrupted index no longer gets the server killed at every start (#2794) | rule:tiada-baris-ledger |
| 536 | `b2a84873` | 1.6.3 | unchecked | P3 | fix(daemon): a long sync of another project no longer gets the shared daemon killed (#2793) | rule:tiada-baris-ledger |
| 537 | `8651990a` | 1.6.3 | fixed | P4 | fix(js,ts): an import spelled with a trailing slash or a ./ segment links its file (#2792) | rule:tiada-baris-ledger;dipetik:b64a0dc0@2026-10-24 |
| 538 | `e69546e4` | 1.6.3 | fixed | P4 | fix(js,ts): code outside tests resolves as if Jest manual mocks were not there (#2790) | rule:tiada-baris-ledger;dipetik:8a495efd@2026-10-24 |
| 539 | `214ef50e` | 1.6.3 | unchecked | P3 | fix(explore): names the query spells that the index never saw are said, not glossed over (#2789) | rule:tiada-baris-ledger |
| 540 | `0953084b` | 1.6.3 | unchecked | P3 | fix(pascal): the receiver calls of a chained Delphi call are indexed (#2787) | rule:tiada-baris-ledger |
| 541 | `7180fd06` | 1.6.3 | unchecked | P3 | fix(js,ts): a dynamic import from Node or a package no longer links to a project namesake (#2788) | rule:tiada-baris-ledger |
| 542 | `c4652307` | 1.6.3 | unchecked | P3 | fix(context): the busiest file is found even when 20 test or generated files outrank it (#2785) | rule:tiada-baris-ledger |
| 543 | `800e582d` | 1.6.3 | unchecked | P3 | fix(go): conversions, external test packages and build-tag twins link as Go builds them (#2784) | rule:tiada-baris-ledger |
| 544 | `1890b10c` | 1.6.3 | unchecked | P3 | fix(explore): a named function too long for its share renders instead of the file's tail (#2783) | rule:tiada-baris-ledger |
| 545 | `0c3e12dd` | 1.6.3 | unchecked | P3 | fix(go): a call further along a chain links the method of the type the chain reaches (#2782) | rule:tiada-baris-ledger |
| 546 | `88ebefa1` | 1.6.3 | fixed | P4 | fix(pascal): calls inside a Delphi `for var x in` loop are indexed (#2781) | rule:tiada-baris-ledger;dipetik:937a233f@2026-10-24 |
| 547 | `929c65c8` | 1.6.3 | unchecked | P3 | fix(pascal): Delphi routines with a parameter attribute like `const [ref]` are indexed (#2778) | rule:tiada-baris-ledger |
| 548 | `57ce5b9c` | 1.6.3 | unchecked | P3 | fix(upgrade): a global npm install is upgraded with -g from any folder, even home (#2777) | rule:tiada-baris-ledger |
| 549 | `c326b6be` | 1.6.3 | unchecked | P3 | fix(go): a function value keeps its link past a local of the same name (#2776) | rule:tiada-baris-ledger |
| 550 | `7dfef845` | 1.6.3 | unchecked | P3 | fix(installer): Hermes keeps your MCP entry and gets no platform_toolsets line (#2774) | rule:tiada-baris-ledger |
| 551 | `5a6917b4` | 1.6.3 | unchecked | P3 | fix(c): a function whose return type is a macro call is indexed (#2773) | rule:tiada-baris-ledger |
| 552 | `0de94978` | 1.6.3 | unchecked | P3 | fix(installer): the Codex table is found however its config.toml writes it (#2771) | rule:tiada-baris-ledger |
| 553 | `6bd217a2` | 1.6.3 | unchecked | P3 | fix(cpp): code that calls operator++ by its name no longer stops an index or sync (#2769) | rule:tiada-baris-ledger |
| 554 | `1ef8866a` | 1.6.3 | not applicable | P4 | test(explore): the cross-call dedup test passes with LF and CRLF checkouts alike (#2772) | rule:subject/scope |
| 555 | `0abae119` | 1.6.3 | unchecked | P3 | fix(installer): a symlinked instructions or config file is written through, not replaced (#2768) | rule:tiada-baris-ledger |
| 556 | `d6e8c91e` | 1.6.3 | unchecked | P3 | fix(installer): upgrade keeps everything around CodeGraph's section in instructions files (#2765) | rule:tiada-baris-ledger |
| 557 | `efff7457` | 1.6.3 | unchecked | P3 | fix(go): a field typed by a dot-imported package resolves in that package (#2764) | rule:tiada-baris-ledger |
| 558 | `bf6f1fa6` | 1.6.3 | unchecked | P3 | fix(dart): a typedef references the types it aliases (#2763) | rule:tiada-baris-ledger |
| 559 | `dbb6aa9b` | 1.6.3 | unchecked | P3 | fix(vbnet): link reads through a namespace or a bare member name, and run the parameterless overload (#2762) | rule:tiada-baris-ledger |
| 560 | `8b5d1d54` | 1.6.3 | not applicable | P4 | chore(scripts): regenerate the Go standard-library method table from Go's source (#2760) | rule:subject/scope |
| 561 | `847f1df7` | 1.6.3 | unchecked | P3 | fix(go): an interface or struct embedding a standard-library type counts its methods (#2759) | rule:tiada-baris-ledger |
| 562 | `1f3a274c` | 1.6.3 | unchecked | P3 | fix(go): a method a type declares in a file the index couldn't read is not its embedded type's (#2757) | rule:tiada-baris-ledger |
| 563 | `a5fe6e1a` | 1.6.3 | unchecked | P3 | fix(go): a call on an indexed element reaches its element type's method (#2755) | rule:tiada-baris-ledger |
| 564 | `553d5d10` | 1.6.3 | unchecked | P3 | fix(sync): an import a name match took follows its module once it resolves another way (#2752) | rule:tiada-baris-ledger |
| 565 | `bbf987e1` | 1.6.3 | unchecked | P3 | fix(explore): the named symbols take turns in the dynamic-dispatch links list (#2751) | rule:tiada-baris-ledger |
| 566 | `f5dfa21f` | 1.6.3 | unchecked | P3 | fix(explore): a symbol written with its package resolves, like `refresh.Discovery.refresh` (#2750) | rule:tiada-baris-ledger |
| 567 | `fc293f00` | 1.6.3 | unchecked | P3 | fix(sync): a default import follows the module's default when an edit moves it (#2749) | rule:tiada-baris-ledger |
| 568 | `3cfd24a4` | 1.6.3 | unchecked | P3 | fix(explore): every dynamic-dispatch link gets its own line, the ones the query names first (#2748) | rule:tiada-baris-ledger |
| 569 | `e450ae3a` | 1.6.3 | unchecked | P3 | fix(go): an unexported interface method is satisfied only from its own package (#2746) | rule:tiada-baris-ledger |
| 570 | `6e247115` | 1.6.3 | unchecked | P3 | fix(go): a call through a func-typed struct field reaches the functions put in it (#2745) | rule:tiada-baris-ledger |
| 571 | `e2482701` | 1.6.3 | unchecked | P3 | fix(sync): a name imported through a barrel links when an edit gives the barrel its re-export (#2744) | rule:tiada-baris-ledger |
| 572 | `51be28d1` | 1.6.3 | unchecked | P3 | fix(extraction): a function in an initializer is referenced once, by what the initializer declares (#2743) | rule:tiada-baris-ledger |
| 573 | `ae0fc631` | 1.6.3 | unchecked | P3 | fix(js,ts): a callee that names nothing records no reference, and a wrapped callee is the plain call (#2742) | rule:tiada-baris-ledger |
| 574 | `aa016926` | 1.6.3 | unchecked | P3 | fix(js,ts): an import from the app's root maps through the app's own tsconfig paths (#2740) | rule:tiada-baris-ledger |
| 575 | `ada14454` | 1.6.3 | unchecked | P3 | fix(ts): a qualified type's last name is a member of what its qualifier names, not any declaration of that name (#2739) | rule:tiada-baris-ledger |
| 576 | `2c4a16d0` | 1.6.3 | unchecked | P3 | fix(react): a wrapper component renders the component it wraps, and owns the calls in its styles (#2738) | rule:tiada-baris-ledger |
| 577 | `7b9c356d` | 1.6.3 | unchecked | P3 | fix(react): a type annotation in a .tsx file names a type, never a same-named component (#2737) | rule:tiada-baris-ledger |
| 578 | `458ad519` | 1.6.3 | unchecked | P3 | fix(ts): a type a module doesn't import is never another module's (#2736) | rule:tiada-baris-ledger |
| 579 | `0c284805` | 1.6.3 | unchecked | P3 | fix(cpp): `->` on a value of one of the project's classes follows its `operator->`, like rocksdb's `FileSystemPtr` and `MultiGetContext::Range::Iterator` (#2735) | rule:tiada-baris-ledger |
| 580 | `4e35e0cb` | 1.6.3 | not applicable | P4 | test(python): the module-resolution tests remove their temp dir after indexing (#2734) | rule:subject/scope |
| 581 | `bdf288a7` | 1.6.3 | unchecked | P3 | fix(cpp): a pimpl's `Rep`, which a header names and its source file defines, is found for the code in that file (#2733) | rule:tiada-baris-ledger |
| 582 | `73f68e18` | 1.6.3 | unchecked | P3 | fix(ts): a call to a parameter of any type links nothing elsewhere (#2732) | rule:tiada-baris-ledger |
| 583 | `5994edb3` | 1.6.3 | unchecked | P3 | fix(cpp): a member declared in an anonymous union, like protobuf's `union { Impl_ _impl_; };`, is found as a member of the class around it (#2731) | rule:tiada-baris-ledger |
| 584 | `81fd0078` | 1.6.3 | unchecked | P3 | fix(cpp): a call through a namespace links no class's method by its name (#2730) | rule:tiada-baris-ledger |
| 585 | `009e4377` | 1.6.3 | unchecked | P3 | fix(cpp): a call through a class the index doesn't hold gets no guess by a shared word (#2729) | rule:tiada-baris-ledger |
| 586 | `accf600e` | 1.6.3 | unchecked | P3 | fix(ts): a declaration in a declare module block is reached through its module (#2728) | rule:tiada-baris-ledger |
| 587 | `f66d0642` | 1.6.3 | unchecked | P3 | fix(cpp): a function is named by its declarator, never by its noexcept, throw or requires clause (#2727) | rule:tiada-baris-ledger |
| 588 | `e97012eb` | 1.6.3 | unchecked | P3 | fix(ts): an interface links the interfaces it extends (#2726) | rule:tiada-baris-ledger |
| 589 | `226ac930` | 1.6.3 | unchecked | P3 | fix(cpp): a call through a written class template specialization, like `formatter<int>::format(…)`, never reaches another specialization's member (#2725) | rule:tiada-baris-ledger |
| 590 | `f6d8f19b` | 1.6.3 | unchecked | P3 | fix(rust): a call through a trait-bounded generic, like `Key::get(…)` with `Key: MapKey`, reaches the bound trait's method (#2724) | rule:tiada-baris-ledger |
| 591 | `ac9f96f8` | 1.6.3 | unchecked | P3 | fix(cpp,rust): a qualified call like `Status::OK()` links the class it names, not one whose name ends the same way (#2723) | rule:tiada-baris-ledger |
| 592 | `17f1453a` | 1.6.3 | unchecked | P3 | fix(rust): a value's declared type is its binding's in scope at the call (#2722) | rule:tiada-baris-ledger |
| 593 | `bd62d9c0` | 1.6.3 | unchecked | P3 | fix(rust): a turbofish call reaches the function the turbofish wraps (#2720) | rule:tiada-baris-ledger |
| 594 | `7324faf6` | 1.6.3 | unchecked | P3 | fix(rust): a call on a field of self reaches the method of the field's declared type (#2719) | rule:tiada-baris-ledger |
| 595 | `a33040f7` | 1.6.3 | unchecked | P3 | fix(js,ts): an import of a package the repository declares itself links to that declaration (#2718) | rule:tiada-baris-ledger |
| 596 | `642c7bb3` | 1.6.3 | unchecked | P3 | fix(python): attribute calls follow the type the class body, a factory or a base gives the attribute (#1926) | rule:tiada-baris-ledger |
| 597 | `4286083a` | 1.6.3 | unchecked | P3 | fix(rust): a for-loop variable or a tuple pattern's name has the type it is bound from (#2717) | rule:tiada-baris-ledger |
| 598 | `e043efbc` | 1.6.3 | unchecked | P3 | fix(resolution): a call through a class name reaches that class, not one whose name contains it (#1935) | rule:tiada-baris-ledger |
| 599 | `f76021db` | 1.6.3 | unchecked | P3 | fix(rust): a local holding a method call's value has the type the method returns (#2716) | rule:tiada-baris-ledger |
| 600 | `23b5ca1b` | 1.6.3 | unchecked | P3 | fix(rust): a call on a local reaches the method of the type it is declared with (#2715) | rule:tiada-baris-ledger |
| 601 | `f5158fac` | 1.6.3 | unchecked | P3 | fix(rust): a name a glob use brings in is an item the globbed module passes on (#2714) | rule:tiada-baris-ledger |
| 602 | `e2aa5d20` | 1.6.3 | unchecked | P3 | fix(rust): a same-file path's inline module is read from its braces, not its indentation (#2713) | rule:tiada-baris-ledger |
| 603 | `818e7803` | 1.6.3 | unchecked | P3 | fix(rust): a trait's associated type named `<T as Trait>::X` or bound as `Trait<X = …>` links only to what it names (#2712) | rule:tiada-baris-ledger |
| 604 | `6fe9dc12` | 1.6.3 | unchecked | P3 | fix(python): resolve imports from the package roots the project has (#1921) | rule:tiada-baris-ledger |
| 605 | `505c355b` | 1.6.3 | unchecked | P3 | fix(rust): a name written through a path is what the path names, not a same-file namesake (#2711) | rule:tiada-baris-ledger |
| 606 | `5e72a43b` | 1.6.3 | unchecked | P3 | fix(rust): a name a use brings in is the item of the module its path walks (#2702) | rule:tiada-baris-ledger |
| 607 | `5a7a4347` | 1.6.3 | unchecked | P3 | fix(rust): a call on what as_mut() hands back reaches the receiver's declared type (#2710) | rule:tiada-baris-ledger |
| 608 | `a31bf2f4` | 1.6.3 | unchecked | P3 | fix(c): a macro alone below an #include <…> no longer hides the next declaration (#2709) | rule:tiada-baris-ledger |
| 609 | `90e2456b` | 1.6.3 | unchecked | P3 | fix(cpp): a bare call on a parameter, local lambda or functor links nothing, not a function elsewhere of its name (#2708) | rule:tiada-baris-ledger |
| 610 | `01cd2877` | 1.6.3 | unchecked | P3 | fix(express): only the handler argument decides whether a route is inline (#1957) | rule:tiada-baris-ledger |
| 611 | `9dc3bc3a` | 1.6.3 | unchecked | P3 | fix(resolution): honour TypeScript `type` modifiers on imports and re-exports (#1955) | rule:tiada-baris-ledger |
| 612 | `8afb970a` | 1.6.3 | unchecked | P3 | fix(ts): an awaited call with type arguments links to its callee (#2595) | rule:tiada-baris-ledger |
| 613 | `63476df6` | 1.6.3 | unchecked | P3 | fix(react): JSX at module scope, in a top-level const or in a test callback renders from where its calls are attributed (#2611) | rule:tiada-baris-ledger |
| 614 | `b95b3168` | 1.6.3 | unchecked | P3 | fix(sync): git sync hooks refresh the project they were installed for (#1965) | rule:tiada-baris-ledger |
| 615 | `e3f23cc4` | 1.6.3 | unchecked | P3 | fix(go): a local's scope ends at its case clause, and a func-typed result's parameters are not locals (#2597) | rule:tiada-baris-ledger |
| 616 | `23ff26be` | 1.6.3 | unchecked | P3 | fix(python): an aliased module import inside a function links its calls (#2607) | rule:tiada-baris-ledger |
| 617 | `4f222a3d` | 1.6.3 | unchecked | P3 | fix(python): the module of a from-import no longer links a same-named variable (#2603) | rule:tiada-baris-ledger |
| 618 | `e4856506` | 1.6.3 | unchecked | P3 | fix(python): a call through a module-level instance links its class's method (#2608) | rule:tiada-baris-ledger |
| 619 | `cc1eb1f9` | 1.6.3 | unchecked | P3 | fix(python): a call on an imported outside module no longer links a same-named project method (#2606) | rule:tiada-baris-ledger |
| 620 | `c8f154b9` | 1.6.3 | unchecked | P3 | fix(explore): pin the dominant-file aggregation to an edges-first plan (#2575) | rule:tiada-baris-ledger |
| 621 | `b5553e23` | 1.6.3 | unchecked | P3 | fix(rust): an impl's associated type or const no longer takes a bare name or a module path (#2707) | rule:tiada-baris-ledger |
| 622 | `6c49bfa6` | 1.6.3 | unchecked | P3 | fix(go): a call through a variable declared with another package's type reaches that type's method (#2706) | rule:tiada-baris-ledger |
| 623 | `70783f31` | 1.6.3 | unchecked | P3 | fix(objc): a message to an ivar or a property reaches the class it is declared as (#2703) | rule:tiada-baris-ledger |
| 624 | `f2f5dee0` | 1.6.3 | unchecked | P3 | fix(rust): a call through a Pin, Rc or Box self reaches the method Rust picks, inherent first (#2701) | rule:tiada-baris-ledger |
| 625 | `8beab37c` | 1.6.3 | unchecked | P3 | fix(resolution): a call that is a braceless if/while/for/do body is a bare call (#2592) | rule:tiada-baris-ledger |
| 626 | `18248d19` | 1.6.3 | not applicable | P4 | docs(agents): describe the instructions-file block the installer writes again (#1962) | rule:subject/scope |
| 627 | `fc470886` | 1.6.3 | unchecked | P3 | fix(agent-eval): accept the trust dialog on "Yes", never type into a bare shell (#1925) | rule:tiada-baris-ledger |
| 628 | `5530676f` | 1.6.3 | unchecked | P3 | fix(rust): a Self:: call is the function of the type whose impl it is in (#2700) | rule:tiada-baris-ledger |
| 629 | `20431527` | 1.6.3 | unchecked | P3 | fix(cpp): every name a declaration lists has its type, like `strings_found` in `ByteBuffer symbols_found, strings_found;` (#2698) | rule:tiada-baris-ledger |
| 630 | `ed895771` | 1.6.3 | unchecked | P3 | fix(objc): a file-scope constant or global is indexed, in an @implementation too (#2699) | rule:tiada-baris-ledger |
| 631 | `60b2f1e7` | 1.6.3 | unchecked | P3 | fix(rust): a call reaches a project impl on a std type only as Rust would pick it (#2697) | rule:tiada-baris-ledger |
| 632 | `3273f20f` | 1.6.3 | unchecked | P3 | fix(objc): a doc comment inside an @implementation documents the method below it (#2696) | rule:tiada-baris-ledger |
| 633 | `036832d3` | 1.6.3 | unchecked | P3 | fix(extraction): a build folder inside src/ is indexed for its Rust files too (#2695) | rule:tiada-baris-ledger |
| 634 | `6f8e6caa` | 1.6.3 | unchecked | P3 | fix(c,cpp): a source implements the header beside it that it reaches through other headers (#2693) | rule:tiada-baris-ledger |
| 635 | `1b12bf5b` | 1.6.3 | unchecked | P3 | fix(objc,c,cpp): an enum declared with NS_ENUM, NS_OPTIONS or CF_ENUM is indexed (#2694) | rule:tiada-baris-ledger |
| 636 | `65d73423` | 1.6.3 | unchecked | P3 | fix(rust): a private item, or one another crate holds, no longer takes a name a file imports (#2692) | rule:tiada-baris-ledger |
| 637 | `40987d77` | 1.6.3 | unchecked | P3 | fix(objc): a macro alone on its line no longer hides the declaration below it (#2691) | rule:tiada-baris-ledger |
| 638 | `6c202bca` | 1.6.3 | unchecked | P3 | fix(objc): a struct, union or enum defined in a variable declaration is indexed (#2690) | rule:tiada-baris-ledger |
| 639 | `12ea27fa` | 1.6.3 | unchecked | P3 | fix(swift): a local declared through try, await or a generic constructor has the type constructed (#2689) | rule:tiada-baris-ledger |
| 640 | `e8b478a0` | 1.6.3 | unchecked | P3 | fix(sync): record only indexed files as synthesis inputs (#2688) | rule:tiada-baris-ledger |
| 641 | `c65f9bb7` | 1.6.3 | unchecked | P3 | fix(extraction): a build folder inside src/ is indexed for its Go and C# files too (#2687) | rule:tiada-baris-ledger |
| 642 | `3308cff0` | 1.6.3 | unchecked | P3 | fix(swift): a call through a prefix operator, try or await keeps its callee and receiver (#2686) | rule:tiada-baris-ledger |
| 643 | `951d575e` | 1.6.3 | unchecked | P3 | fix(resolution): a barrel's `export { A } from './x'` links what ./x exports, not a namesake (#2685) | rule:tiada-baris-ledger |
| 644 | `32b839ac` | 1.6.3 | unchecked | P3 | fix(c,cpp): a name in C or C++ code outside tests links to what the file's own includes declare (#2684) | rule:tiada-baris-ledger |
| 645 | `c58f0417` | 1.6.3 | unchecked | P3 | fix(swift): a call written after try! links what it calls on Windows (#2683) | rule:tiada-baris-ledger |
| 646 | `22e9f7b3` | 1.6.3 | unchecked | P3 | fix(go): variables declared in a var ( … ) block are indexed (#2682) | rule:tiada-baris-ledger |
| 647 | `16d1c95f` | 1.6.3 | unchecked | P3 | fix(extraction): a build folder inside src/ is indexed for its TypeScript, JSX, Vue, Svelte and Astro files (#2681) | rule:tiada-baris-ledger |
| 648 | `6e68a11b` | 1.6.3 | unchecked | P3 | fix(go): a constant in a const ( … ) group keeps its own doc comment (#2680) | rule:tiada-baris-ledger |
| 649 | `f43432c8` | 1.6.3 | unchecked | P3 | fix(go): a comment directive like //go:embed is not part of a declaration's doc (#2679) | rule:tiada-baris-ledger |
| 650 | `23f728fa` | 1.6.3 | unchecked | P3 | fix(go): a comment a blank line separates from a declaration is not its doc (#2678) | rule:tiada-baris-ledger |
| 651 | `22d420ec` | 1.6.3 | unchecked | P3 | fix(react): a name the file destructures at its top renders no JSX child (#2677) | rule:tiada-baris-ledger |
| 652 | `24ea3c54` | 1.6.3 | unchecked | P3 | fix(react): a name a component destructures, or a function around it binds, renders no JSX child (#2676) | rule:tiada-baris-ledger |
| 653 | `bb8a0f73` | 1.6.3 | unchecked | P3 | fix(c,cpp): a name in a C or C++ test links to what the test's own includes declare (#2675) | rule:tiada-baris-ledger |
| 654 | `bf6995e9` | 1.6.3 | unchecked | P3 | fix(js): a JavaScript file's import of a TypeScript module links that module (#2674) | rule:tiada-baris-ledger |
| 655 | `ab6ec218` | 1.6.3 | unchecked | P3 | fix(js,ts): a function value imported from the project links only to what its import binds (#2673) | rule:tiada-baris-ledger |
| 656 | `a50104c8` | 1.6.3 | unchecked | P3 | fix(react-router): read every table a route-building function returns, and the one behind useMemo (#2672) | rule:tiada-baris-ledger |
| 657 | `b8f81e2c` | 1.6.3 | unchecked | P3 | fix(js,ts): a function value imported from a package no longer links a project function of that name (#2671) | rule:tiada-baris-ledger |
| 658 | `1aebd3a3` | 1.6.3 | unchecked | P3 | fix(react-router): a route that renders `<Outlet />` renders nothing of its own (#2670) | rule:tiada-baris-ledger |
| 659 | `3695818f` | 1.6.3 | unchecked | P3 | fix(sync): an import of a folder further up links its index file when it appears (#2669) | rule:tiada-baris-ledger |
| 660 | `654a853f` | 1.6.3 | unchecked | P3 | fix(react-router): read the table a function returns when a variable hands it to the router (#2668) | rule:tiada-baris-ledger |
| 661 | `437b5c32` | 1.6.3 | unchecked | P3 | fix(sync): an import links an added file whose name a popular import shares (#2666) | rule:tiada-baris-ledger |
| 662 | `5c1e55f4` | 1.6.3 | unchecked | P3 | fix(go): a call on a package-level variable or constant links through the type it is declared with (#2667) | rule:tiada-baris-ledger |
| 663 | `a6cfb523` | 1.6.3 | unchecked | P3 | fix(sync): an import a barrel passes on under another name relinks when its module gains it (#2665) | rule:tiada-baris-ledger |
| 664 | `90d6501b` | 1.6.3 | unchecked | P3 | fix(go): a call of a standard method name like `err.Error()` links to its receiver's declared type, never to one it shares a word with (#2664) | rule:tiada-baris-ledger |
| 665 | `0d33925a` | 1.6.3 | unchecked | P3 | fix(ts): a method whose name has a $ resolves through its receiver's type (#2662) | rule:tiada-baris-ledger |
| 666 | `b4e10138` | 1.6.3 | unchecked | P3 | fix(ts): a receiver a dependency-injection call sets up has the class it is given (#2661) | rule:tiada-baris-ledger |
| 667 | `93f85d10` | 1.6.3 | unchecked | P3 | fix(go): an explicitly named import owns its name over an unaliased import's last path element (#2660) | rule:tiada-baris-ledger |
| 668 | `383c2cd9` | 1.6.3 | unchecked | P3 | fix(go): an interface's methods link the types their signatures name (#2659) | rule:tiada-baris-ledger |
| 669 | `6692e051` | 1.6.3 | unchecked | P3 | fix(go): an unexported name links its own package's declaration, and a local binding shadows the package (#2658) | rule:tiada-baris-ledger |
| 670 | `c38f2678` | 1.6.3 | unchecked | P3 | fix(ts): a supertype import that names a constant reaches the interface beside it (#2657) | rule:tiada-baris-ledger |
| 671 | `0c22acf3` | 1.6.3 | unchecked | P3 | fix(ts): a call on a known class goes through that class's own bases (#2656) | rule:tiada-baris-ledger |
| 672 | `a944ec35` | 1.6.3 | unchecked | P3 | fix(go): a struct links the types its fields are declared with (#2655) | rule:tiada-baris-ledger |
| 673 | `c7b50382` | 1.6.3 | unchecked | P3 | fix(ts): index abstract methods as methods of their class (#2653) | rule:tiada-baris-ledger |
| 674 | `de3eb71d` | 1.6.3 | unchecked | P3 | fix(js,ts): an import written from a jsconfig or tsconfig baseUrl links the file it names (#2649) | rule:tiada-baris-ledger |
| 675 | `d3a778d0` | 1.6.3 | unchecked | P3 | fix(ts): a class extends the class after its type parameters (#2648) | rule:tiada-baris-ledger |
| 676 | `6071c9e4` | 1.6.3 | unchecked | P3 | fix(ts): a field set through a wrapper has the wrapped class's type (#2647) | rule:tiada-baris-ledger |
| 677 | `b210e0eb` | 1.6.3 | unchecked | P3 | fix(ts): a this.<field> call finds a field a base class declares (#2645) | rule:tiada-baris-ledger |
| 678 | `b860b214` | 1.6.3 | unchecked | P3 | fix(ts): a call on an imported value links to the class its file imports (#2644) | rule:tiada-baris-ledger |
| 679 | `34b17f6b` | 1.6.3 | unchecked | P3 | fix(ts): a local annotated as one of a type's properties has that property's type (#2640) | rule:tiada-baris-ledger |
| 680 | `10e316d9` | 1.6.3 | unchecked | P3 | fix(ts): a typed call links to the method of the class the file imports (#2641) | rule:tiada-baris-ledger |
| 681 | `fb213d0b` | 1.6.3 | unchecked | P3 | fix(ts): an array method on a local annotated as an array of a class links to nothing, not the class's method (#2639) | rule:tiada-baris-ledger |
| 682 | `8ed02020` | 1.6.3 | unchecked | P3 | fix(resolution): workspace globs reach nested members, and a negated glob leaves members out (#2638) | rule:tiada-baris-ledger |
| 683 | `53ad0d48` | 1.6.3 | unchecked | P3 | fix(sync): a member call on a local typed by an imported class links when the class's module changes (#2637) | rule:tiada-baris-ledger |
| 684 | `986de95c` | 1.6.3 | unchecked | P3 | fix(vue): an import through `@/` or `~/` in a Vue project links the module's file (#2633) | rule:tiada-baris-ledger |
| 685 | `baf19067` | 1.6.3 | unchecked | P3 | fix(sync): a member reference through an import binding links its module when the module changes (#2630) | rule:tiada-baris-ledger |
| 686 | `3be906fc` | 1.6.3 | not applicable | P4 | test: stop index-daemon-rebuild leaving a suspended daemon on Windows (#2629) | rule:subject/scope |
| 687 | `e2b0cf5e` | 1.6.3 | unchecked | P3 | fix(cpp): a call on an inherited member reached through a chain, like `options.statistics->getTickerCount(…)` on a RocksDB `Options`, links to the member's class (#2628) | rule:tiada-baris-ledger |
| 688 | `e8ec7fd8` | 1.6.3 | unchecked | P3 | fix(cpp): a call on a member reached through other members, like `thread->rand.Next()` on a `Random64`, links to the method of the member's class (#2627) | rule:tiada-baris-ledger |
| 689 | `6e884d7b` | 1.6.3 | unchecked | P3 | fix(cpp): a call on a member reached through other members, like `options.cf_paths.emplace_back(…)` on a `std::vector`, no longer links to a project method of that name (#2626) | rule:tiada-baris-ledger |
| 690 | `a2570695` | 1.6.3 | not applicable | P4 | test: wait for what holds an MCP test's dir before removing it (#2624) | rule:subject/scope |
| 691 | `2344ce07` | 1.6.3 | not applicable | P4 | test: stop test runs leaving temp dirs behind (#2622) | rule:subject/scope |
| 692 | `19813544` | 1.6.3 | unchecked | P3 | fix(cpp): of two overloads alike but for a `const`, like protobuf's `DynamicCastMessage(const MessageLite*)` and `DynamicCastMessage(MessageLite*)`, a call reaches the one C++ picks (#2618) | rule:tiada-baris-ledger |
| 693 | `0893606e` | 1.6.3 | unchecked | P3 | fix(cpp): a call on what a container's `front()`/`back()`/`at()` or a holder's `get()`/`value()` returns, like rocksdb's `edits.back()->MarkAtomicGroup(…)`, calls the element's method (#2616) | rule:tiada-baris-ledger |
| 694 | `98127e54` | 1.6.3 | unchecked | P3 | fix(c): a header's definition for a flag nothing sets, like lua-cjson's `#ifdef USE_INTERNAL_FPCONV` `fpconv_init`, gives way to the source file the build compiles (#2615) | rule:tiada-baris-ledger |
| 695 | `dc4ccf6b` | 1.6.3 | unchecked | P3 | fix(c): a C call, like redis's `mstime()`, reaches the function its own file can see, past another file's `static` copy (#2613) | rule:tiada-baris-ledger |
| 696 | `4a591aee` | 1.6.3 | unchecked | P3 | fix(cpp): a call to an overloaded free function, like protobuf's `ParseWithLimit(limit, data, result)`, reaches the overload its arguments fit (#2612) | rule:tiada-baris-ledger |
| 697 | `627018eb` | 1.6.3 | unchecked | P3 | fix(cpp): an explicit specialization, like protobuf's `WireFormatLite::ReadPrimitive<int32_t, WireFormatLite::TYPE_INT32>`, is named after its template (#2609) | rule:tiada-baris-ledger |
| 698 | `f7951a13` | 1.6.3 | unchecked | P3 | fix(cpp): a method a macro of its file defines, like protobuf's `PROTOBUF_DEFINE_ACCESSOR(FieldDescriptor, number, int)`, is indexed where the macro is invoked (#2605) | rule:tiada-baris-ledger |
| 699 | `4727a068` | 1.6.3 | unchecked | P3 | fix(cpp): a call on an element read by subscript, `statuses[i].IsNotFound()`, calls the element's method (#2602) | rule:tiada-baris-ledger |
| 700 | `8f951e59` | 1.6.3 | unchecked | P3 | fix(cpp): a call on the member of the pair a map's iterator points at, `it->second.Flush()`, calls the value's method (#2601) | rule:tiada-baris-ledger |
| 701 | `18efc8c9` | 1.6.3 | unchecked | P3 | fix(cpp): a call on a dereferenced iterator or pointer, `(*it)->Visit()`, calls the method of what it points at (#2598) | rule:tiada-baris-ledger |
| 702 | `c29caf2a` | 1.6.3 | unchecked | P3 | fix(cpp): an `auto` local holding a library container's iterator calls the element's method through `->` (#2579) | rule:tiada-baris-ledger |
| 703 | `8fe31569` | 1.6.3 | unchecked | P3 | fix(cpp): a `->` call on a declared container iterator calls the element's method (#2576) | rule:tiada-baris-ledger |
| 704 | `c71a3d03` | 1.6.3 | unchecked | P3 | fix(cpp): a receiver declared as a class template's member type, like SkipList<Key, Comparator>::Iterator, is that template's member (#2573) | rule:tiada-baris-ledger |
| 705 | `8f1f842b` | 1.6.3 | unchecked | P3 | fix(cpp): a receiver type written from the global scope is looked up there, and a far lowercase outside type reaches no namesake (#2569) | rule:tiada-baris-ledger |
| 706 | `759acbbc` | 1.6.3 | unchecked | P3 | fix(cpp): an alias of a type written from the global scope names that global type (#2568) | rule:tiada-baris-ledger |
| 707 | `00d7430e` | 1.6.3 | unchecked | P3 | fix(cpp): a qualified receiver type never reaches a class that only shares its last name, and rocksdb::DB is RocksDB's own (#2567) | rule:tiada-baris-ledger |
| 708 | `eec9288a` | 1.6.3 | unchecked | P3 | fix(react): a tag written in a comment or a string renders no JSX child (#2564) | rule:tiada-baris-ledger |
| 709 | `3f714bcc` | 1.6.3 | unchecked | P3 | fix(jsx): a .jsx component links to the file-scope values it reads, as in .js and .tsx (#2561) | rule:tiada-baris-ledger |
| 710 | `8206c8c2` | 1.6.3 | unchecked | P3 | fix(react): a JSX tag imported from the project renders what its module exports (#2563) | rule:tiada-baris-ledger |
| 711 | `d0bb9be5` | 1.6.3 | unchecked | P3 | fix(react): a component a file declares itself as a value is what its JSX renders (#2420) | rule:tiada-baris-ledger |
| 712 | `9b237093` | 1.6.3 | unchecked | P3 | fix(sync): a lazy route relinks a page that appears below its barrel (#2560) | rule:tiada-baris-ledger |
| 713 | `e30a2c16` | 1.6.3 | unchecked | P3 | fix(react-router): a lazy route follows a barrel that re-exports an import (#2558) | rule:tiada-baris-ledger |
| 714 | `5da4a41d` | 1.6.3 | unchecked | P3 | fix(explore): tests and examples the engine knows stay out of explore's answer (#2557) | rule:tiada-baris-ledger |
| 715 | `1753472a` | 1.6.3 | unchecked | P3 | fix(cpp): a call of a member template with explicit template arguments has the type the template returns (#2556) | rule:tiada-baris-ledger |
| 716 | `e03ff673` | 1.6.3 | unchecked | P3 | fix(cpp): a receiver declared over more than one line has its type read (#2555) | rule:tiada-baris-ledger |
| 717 | `8cba7e53` | 1.6.3 | unchecked | P3 | fix(cpp): a nullptr argument picks the std::nullptr_t overload, and no call links to a deleted overload (#2554) | rule:tiada-baris-ledger |
| 718 | `24286218` | 1.6.3 | unchecked | P3 | fix(cpp): a comparison or shift in a call's arguments opens no template, and a declared type's template arguments pair their brackets (#2553) | rule:tiada-baris-ledger |
| 719 | `d4b9c2b4` | 1.6.3 | unchecked | P3 | fix(cpp): a line starting with `*` is read as code, and block comments and string literals are blanked before declarations are read (#2552) | rule:tiada-baris-ledger |
| 720 | `d94a92ea` | 1.6.3 | unchecked | P3 | fix(cpp): a gtest TEST_F or TEST_P body finds its fixture's types, and a function's local class is seen only from that function (#2551) | rule:tiada-baris-ledger |
| 721 | `754cc45a` | 1.6.3 | unchecked | P3 | fix(cpp): an alias naming a class through a derived class leads to the class it inherits (#2549) | rule:tiada-baris-ledger |
| 722 | `6df48276` | 1.6.3 | unchecked | P3 | fix(cpp): a call through a class reaches that class's own or inherited method, never a nested or namesake class's (#2548) | rule:tiada-baris-ledger |
| 723 | `34dd3d2f` | 1.6.3 | unchecked | P3 | fix(cpp): a nested class defined out of line is indexed under its name, and a construction makes the class C++ finds (#2542) | rule:tiada-baris-ledger |
| 724 | `a6ceb047` | 1.6.3 | unchecked | P3 | fix(cpp): a call to an overloaded method links to the overload its arguments fit (#2541) | rule:tiada-baris-ledger |
| 725 | `61cb4188` | 1.6.3 | unchecked | P3 | fix(cpp): a call or type name never links to what only another source file can see (#2538) | rule:tiada-baris-ledger |
| 726 | `0cea43e9` | 1.6.3 | unchecked | P3 | fix(cpp): `->` on an absl::StatusOr reaches the class it holds; a using-declared member of a dependent base is found (#2539) | rule:tiada-baris-ledger |
| 727 | `8d918067` | 1.6.3 | unchecked | P3 | fix(cpp): a bare call in a gtest TEST_F or TEST_P body reaches the fixture's method (#2537) | rule:tiada-baris-ledger |
| 728 | `bb817d45` | 1.6.3 | unchecked | P3 | fix(cpp): structured bindings and function wrappers give their types to calls on them (#2540) | rule:tiada-baris-ledger |
| 729 | `fedda297` | 1.6.3 | unchecked | P3 | fix(cpp): a declaration with a qualifier or annotation around its name gives its type to calls on it (#2536) | rule:tiada-baris-ledger |
| 730 | `df3ce972` | 1.6.3 | unchecked | P3 | fix(cpp): a call on a data member of the caller's class reaches its type's method, wherever the class is declared (#2533) | rule:tiada-baris-ledger |
| 731 | `79cd737b` | 1.6.3 | unchecked | P3 | fix(cpp): a call on an `auto` variable or a chained call reaches the class C++ finds, not a namesake (#2532) | rule:tiada-baris-ledger |
| 732 | `c19f0284` | 1.6.3 | unchecked | P3 | fix(cpp): a declaration inside a string literal is not a receiver's declaration (#2531) | rule:tiada-baris-ledger |
| 733 | `85201e95` | 1.6.3 | unchecked | P3 | fix(cpp): a smart pointer's held class lacking a method gets no edge only when its bases are known (#2530) | rule:tiada-baris-ledger |
| 734 | `80e4b459` | 1.6.3 | unchecked | P3 | fix(sync): an import moves to an added file that outranks the one it found (#2529) | rule:tiada-baris-ledger |
| 735 | `4f3eaf33` | 1.6.3 | unchecked | P3 | fix(resolution): component and scoped-alias imports link the module file (#2528) | rule:tiada-baris-ledger |
| 736 | `041db101` | 1.6.3 | unchecked | P3 | fix(ts): a re-export imports its module, and sync follows barrels of barrels (#2526) | rule:tiada-baris-ledger |
| 737 | `7ba8eee4` | 1.6.3 | unchecked | P3 | fix(sync): imports through a re-exporting module follow it when it is deleted or added (#2512) | rule:tiada-baris-ledger |
| 738 | `a3fdb920` | 1.6.3 | unchecked | P3 | fix(sync): a Python import of a name a package re-exports links when the package appears later (#2507) | rule:tiada-baris-ledger |
| 739 | `5171a6aa` | 1.6.3 | unchecked | P3 | fix(sync): a Python import alias links its module when the module appears later (#2501) | rule:tiada-baris-ledger |
| 740 | `fc0da38f` | 1.6.3 | unchecked | P3 | fix(cpp): a call on a declared pointer, value or reference reaches the class its type names, not a namesake (#2493) | rule:tiada-baris-ledger |
| 741 | `01ab45d0` | 1.6.3 | unchecked | P3 | fix(cpp): a range-based for loop over `auto` elements has the element type of its range (#2492) | rule:tiada-baris-ledger |
| 742 | `8a5ba3d0` | 1.6.3 | unchecked | P3 | fix(go): a call through a parameter or local named like a standard-library package reaches the project's method (#2489) | rule:tiada-baris-ledger |
| 743 | `1d3619d6` | 1.6.3 | unchecked | P3 | fix(c,cpp): a file in a unittests/ or foo_unittest/ folder is a test (#2484) | rule:tiada-baris-ledger |
| 744 | `1ce1167e` | 1.6.3 | not applicable | P4 | test(js,ts): pin require().default and abstract classes to the declared default (#2481) | rule:subject/scope |
| 745 | `a9781b0e` | 1.6.3 | unchecked | P3 | fix(react-router): a lazy route links the page its loader picks (#2480) | rule:tiada-baris-ledger |
| 746 | `fa56256c` | 1.6.3 | unchecked | P3 | fix(cpp): a call a method makes with no receiver links to its class's own or inherited method (#2479) | rule:tiada-baris-ledger |
| 747 | `16bc05a2` | 1.6.3 | unchecked | P3 | fix(go): a call through a local bound from a type assertion reaches the asserted type's method (#2478) | rule:tiada-baris-ledger |
| 748 | `09511055` | 1.6.3 | unchecked | P3 | fix(react): a tag that passes type arguments renders its generic component (#2476) | rule:tiada-baris-ledger |
| 749 | `34183992` | 1.6.3 | unchecked | P3 | fix(react,vue): a tag imported from a package renders no project namesake (#2475) | rule:tiada-baris-ledger |
| 750 | `c0f45c7d` | 1.6.3 | unchecked | P3 | fix(cpp): a `->` call on a smart pointer or optional reaches the type it holds (#2440) | rule:tiada-baris-ledger |
| 751 | `33c14361` | 1.6.3 | unchecked | P3 | fix(js,ts): a default import is what `export default` declares, not the first exported function (#2432) | rule:tiada-baris-ledger |
| 752 | `b8b3eb97` | 1.6.3 | unchecked | P3 | fix(cpp): a range-based for loop's variable has the type the loop declares (#2439) | rule:tiada-baris-ledger |
| 753 | `b994365b` | 1.6.3 | unchecked | P3 | fix(sync): a route rendering a same-file lazy value follows its module, and a new component gets its JSX edges (#2452) | rule:tiada-baris-ledger |
| 754 | `cd97bb37` | 1.6.3 | unchecked | P3 | fix(context): call paths label synthesized hops like explore, not as events (#2428) | rule:tiada-baris-ledger |
| 755 | `b635dd46` | 1.6.3 | unchecked | P3 | fix(go): a type declared on its own keeps its doc comment (#2438) | rule:tiada-baris-ledger |
| 756 | `e47cb258` | 1.6.3 | unchecked | P3 | fix(sync): a reference through an import binding links its module when the module appears later (#2450) | rule:tiada-baris-ledger |
| 757 | `78f5c889` | 1.6.3 | unchecked | P3 | fix(react): a typed styled component is a component, not a constant (#2429) | rule:tiada-baris-ledger |
| 758 | `7a796541` | 1.6.3 | unchecked | P3 | fix(cpp): a call written from the global scope links the declaration of exactly that name (#2445) | rule:tiada-baris-ledger |
| 759 | `235387ec` | 1.6.3 | unchecked | P3 | fix(c,cpp): a struct, class, union or enum defined in a variable declaration is indexed (#2446) | rule:tiada-baris-ledger |
| 760 | `462def1f` | 1.6.3 | unchecked | P3 | fix(explore): a Flow through an interface goes through the implementation the query names (#2453) | rule:tiada-baris-ledger |
| 761 | `cdf06812` | 1.6.3 | unchecked | P3 | fix(cpp): a receiver declared with nested template arguments calls its own class's method (#2443) | rule:tiada-baris-ledger |
| 762 | `ce78b63d` | 1.6.3 | unchecked | P3 | fix(go): implementing an interface needs matching parameter and result counts (#2447) | rule:tiada-baris-ledger |
| 763 | `16344af8` | 1.6.3 | unchecked | P3 | fix(react-router): a lazy route links the page a barrel module forwards (#2436) | rule:tiada-baris-ledger |
| 764 | `51000e3a` | 1.6.3 | unchecked | P3 | fix(go): a defined type links the types it is defined from (#2441) | rule:tiada-baris-ledger |
| 765 | `ca90841f` | 1.6.3 | unchecked | P3 | perf(resolution): read a bare-recorded call's receiver on its own line first — graph byte-identical (#2431) | rule:tiada-baris-ledger |
| 766 | `2c807f5c` | 1.6.3 | unchecked | P3 | fix(js,ts): a catch-all or node_modules path alias no longer makes package imports look local (#2437) | rule:tiada-baris-ledger |
| 767 | `c051ea0a` | 1.6.3 | unchecked | P3 | fix(go): a dotted call is written through its own receiver, and a local named like an import is that variable (#2448) | rule:tiada-baris-ledger |
| 768 | `1fb8691d` | 1.6.3 | unchecked | P3 | fix(c,cpp): a file named like a Google unittest, foo_unittest.cc, is a test (#2434) | rule:tiada-baris-ledger |
| 769 | `3de5bef0` | 1.6.3 | unchecked | P3 | fix(go): a call through a type assertion reaches the asserted type's method (#2444) | rule:tiada-baris-ledger |
| 770 | `9a1d4bd9` | 1.6.3 | unchecked | P3 | fix(js,ts): `require('./x').default` reaches an ES module's default export (#2433) | rule:tiada-baris-ledger |
| 771 | `cdb994b4` | 1.6.3 | unchecked | P3 | fix(cpp): a class keeps its members past attribute macros the parser can't read (#2449) | rule:tiada-baris-ledger |
| 772 | `883504d2` | 1.6.3 | unchecked | P3 | fix(go): a call on an embedded struct's method does not reach the embedder's method of that name (#2430) | rule:tiada-baris-ledger |
| 773 | `47311494` | 1.6.3 | unchecked | P3 | fix(react): a type argument or a name the component binds itself renders no JSX child (#2442) | rule:tiada-baris-ledger |
| 774 | `ed199e60` | 1.6.3 | unchecked | P3 | fix(go): a type alias `type A = B` is indexed and links to the type it names (#2417) | rule:tiada-baris-ledger |
| 775 | `61f8b09c` | 1.6.3 | unchecked | P3 | fix(cpp): a receiver declared as a std or other outside type with a lowercase name calls that type's own member (#2413) | rule:tiada-baris-ledger |
| 776 | `2f2afea8` | 1.6.3 | unchecked | P3 | fix(go): a defined type implements the interfaces its methods satisfy (#2419) | rule:tiada-baris-ledger |
| 777 | `d348d301` | 1.6.3 | unchecked | P3 | fix(sync): a navigation call links its route when the route appears later (#2425) | rule:tiada-baris-ledger |
| 778 | `3bf6b8f1` | 1.6.3 | unchecked | P3 | fix(go): a type in a signature or composite literal links a type, never a method of its name (#2416) | rule:tiada-baris-ledger |
| 779 | `9d07864e` | 1.6.3 | unchecked | P3 | fix(cpp): a class keeps its namespaces and enclosing class past code the parser misreads (#2426) | rule:tiada-baris-ledger |
| 780 | `19f91e27` | 1.6.3 | unchecked | P3 | fix(frameworks): a framework resolves only references written in its own languages (#2415) | rule:tiada-baris-ledger |
| 781 | `f261fda5` | 1.6.3 | unchecked | P3 | fix(js,ts): `import { default as X }` is the module's default import (#2412) | rule:tiada-baris-ledger |
| 782 | `388b2527` | 1.6.3 | unchecked | P3 | fix(sync): a route links the module it lazily loads when the module appears later (#2422) | rule:tiada-baris-ledger |
| 783 | `855eca26` | 1.6.3 | unchecked | P3 | fix(go): a call through an interface reaches a method the struct gets by embedding (#2414) | rule:tiada-baris-ledger |
| 784 | `8f0766cc` | 1.6.3 | unchecked | P3 | fix(resolution): a large minified JS bundle no longer stalls resolving on Node 22 (#2424) | rule:tiada-baris-ledger |
| 785 | `c54b7269` | 1.6.3 | unchecked | P3 | fix(react-router): a JSX index route is the page at its parent's address, inside the layout around it (#2423) | rule:tiada-baris-ledger |
| 786 | `22a7ba85` | 1.6.3 | unchecked | P3 | fix(c,cpp): a file named like a test is visible to the code that includes it (#2421) | rule:tiada-baris-ledger |
| 787 | `e0bbb662` | 1.6.3 | unchecked | P3 | fix(dead-code): a type that declare module or declare global merges outward is not dead (#2418) | rule:tiada-baris-ledger |
| 788 | `d8a7f868` | 1.6.3 | unchecked | P3 | fix(go): an unaliased import is also known by the name goimports assumes for its package (#2410) | rule:tiada-baris-ledger |
| 789 | `73797bf1` | 1.6.3 | not applicable | P4 | test(sync): compare synced graphs with an index rebuilt from scratch (#2411) | rule:subject/scope |
| 790 | `31c3328d` | 1.6.3 | unchecked | P3 | fix(sync): a Liquid section or snippet reference links its file when the file appears later (#2403) | rule:tiada-baris-ledger |
| 791 | `5ace306b` | 1.6.3 | not applicable | P4 | fix(kernel): a Go value like `wm.new` or `raft.None` keeps its function ref (#2401) | rule:subject/scope |
| 792 | `4040eab9` | 1.6.3 | unchecked | P3 | fix(cpp): a base class links to the class C++ name lookup finds, not a namesake (#2407) | rule:tiada-baris-ledger |
| 793 | `fe951835` | 1.6.3 | unchecked | P3 | fix(go): satisfying an interface counts the methods embedding brings in (#2402) | rule:tiada-baris-ledger |
| 794 | `dd706469` | 1.6.3 | unchecked | P3 | fix(react-router): read route tables another file hands the router (#2400) | rule:tiada-baris-ledger |
| 795 | `787f75fb` | 1.6.3 | unchecked | P3 | fix(go): a type written bare links its own package's, not a namesake struct elsewhere (#2408) | rule:tiada-baris-ledger |
| 796 | `9a515c3e` | 1.6.3 | unchecked | P3 | fix(dead-code): a method a framework calls by decorator or by name is not dead (#2405) | rule:tiada-baris-ledger |
| 797 | `02d22aeb` | 1.6.3 | unchecked | P3 | fix(cpp): a receiver declared through a typedef or using alias calls the type it names (#2399) | rule:tiada-baris-ledger |
| 798 | `9a274a4b` | 1.6.3 | unchecked | P3 | fix(angular): a binding, interpolation or control-flow block links the member it calls (#2398) | rule:tiada-baris-ledger |
| 799 | `24501fa6` | 1.6.3 | unchecked | P3 | fix(go): an interface links the interfaces it embeds (#2397) | rule:tiada-baris-ledger |
| 800 | `f797b8ca` | 1.6.3 | unchecked | P3 | fix(liquid): a Shopify theme's sections and snippets resolve only inside that theme (#2396) | rule:tiada-baris-ledger |
| 801 | `c513f147` | 1.6.3 | unchecked | P3 | fix(frameworks): detection reads an app's package.json three or more levels down (#2395) | rule:tiada-baris-ledger |
| 802 | `ac1f430d` | 1.6.3 | unchecked | P3 | fix(c,cpp): a pointer, array or function member is not a supertype (#2394) | rule:tiada-baris-ledger |
| 803 | `0a670dc8` | 1.6.3 | unchecked | P3 | fix(liquid): JSON under templates/ or sections/ is Liquid only inside a Shopify theme (#2393) | rule:tiada-baris-ledger |
| 804 | `3f5a9e2e` | 1.6.3 | unchecked | P3 | fix(sync): an import links the file it names when that file appears later (#2392) | rule:tiada-baris-ledger |
| 805 | `83f54a18` | 1.6.3 | unchecked | P3 | fix(dart): a library links the files its part directives name (#2391) | rule:tiada-baris-ledger |
| 806 | `837a1866` | 1.6.3 | unchecked | P3 | fix(dart): a call through an import prefix reaches only what that import exports (#2389) | rule:tiada-baris-ledger |
| 807 | `d2fb323e` | 1.6.3 | unchecked | P3 | fix(dart): an annotation links the constant or constructor it names, even behind a comment (#2390) | rule:tiada-baris-ledger |
| 808 | `631df013` | 1.6.3 | unchecked | P3 | fix(dart): an import or export links the file its URI names, not a namesake (#2388) | rule:tiada-baris-ledger |
| 809 | `99246848` | 1.6.3 | unchecked | P3 | fix(dart): a member keeps the dartdoc written above its annotations (#2387) | rule:tiada-baris-ledger |
| 810 | `0c860c00` | 1.6.3 | unchecked | P3 | fix(dart): a bare call or type name reaches only what its library can see (#2386) | rule:tiada-baris-ledger |
| 811 | `249d9a86` | 1.6.3 | unchecked | P3 | fix(dart): a comment inside a member chain no longer loses a call or a read (#2385) | rule:tiada-baris-ledger |
| 812 | `5f5b8db6` | 1.6.3 | unchecked | P3 | fix(js,ts): find a store exported by an export { } list when its name starts or ends with $ (#2384) | rule:tiada-baris-ledger |
| 813 | `d500e58a` | 1.6.3 | unchecked | P3 | fix(dart): link a call chained on a generic lookup like BlocProvider.of<T>(…) (#750) (#2383) | rule:tiada-baris-ledger |
| 814 | `1b752de2` | 1.6.3 | unchecked | P3 | fix(dart): a member with no body keeps its dartdoc and annotations (#2382) | rule:tiada-baris-ledger |
| 815 | `3f96f80f` | 1.6.3 | unchecked | P3 | fix(dart): link generic calls the parser reads as two comparisons (#2375) | rule:tiada-baris-ledger |
| 816 | `652c36b7` | 1.6.3 | unchecked | P3 | fix(dart): index const constructors and redirecting factories; a call through a type stays on that type (#2380) | rule:tiada-baris-ledger |
| 817 | `4d6168a7` | 1.6.3 | unchecked | P3 | fix(dart): a bare call to a parameter or local links nothing (#2379) | rule:tiada-baris-ledger |
| 818 | `05712869` | 1.6.3 | unchecked | P3 | fix(js,ts): link calls through an import whose name contains $ (#2378) | rule:tiada-baris-ledger |
| 819 | `5a11cd7a` | 1.6.3 | unchecked | P3 | fix(vbnet): link fields and properties read or written through a value (#2377) | rule:tiada-baris-ledger |
| 820 | `b7e05f3c` | 1.6.3 | unchecked | P3 | fix(dart): link a chained call only through its receiver's declared types (#750) (#2376) | rule:tiada-baris-ledger |
| 821 | `6421644e` | 1.6.3 | unchecked | P3 | fix(dart): link calls in top-level and field initializers (#2367) | rule:tiada-baris-ledger |
| 822 | `5b73d0fd` | 1.6.3 | unchecked | P3 | fix(js,ts): find a store exported on a later line when its name contains $ (#2366) | rule:tiada-baris-ledger |
| 823 | `fe7542b6` | 1.6.3 | unchecked | P3 | fix(vbnet): index names that begin with a keyword (SharedCache, Dimension, Sub NewItem) (#2365) | rule:tiada-baris-ledger |
| 824 | `aeb8f955` | 1.6.3 | not applicable | P4 | fix(kernel): find a store exported on a later line in CRLF TS/JS files (#2364) | rule:subject/scope |
| 825 | `f40db4b9` | 1.6.3 | unchecked | P3 | fix(js,ts): index the functions in every named object literal, not only exported ones (#2300) (#2363) | rule:tiada-baris-ledger |
| 826 | `023fc311` | 1.6.3 | unchecked | P3 | fix(axum,actix): link a route to a handler written below its call (#2326) (#2359) | rule:tiada-baris-ledger |
| 827 | `ed1a89fb` | 1.6.3 | unchecked | P3 | fix(rust): a variant path references the enum that declares it (#2328) (#2354) | rule:tiada-baris-ledger |
| 828 | `7210d2fd` | 1.6.3 | unchecked | P3 | perf(resolution): remove the JS indexing regressions since 1.6.2; the summary time covers the whole run (#2334) (#2362) | rule:tiada-baris-ledger |
| 829 | `deac7710` | 1.6.3 | unchecked | P3 | fix(go): resolve unexported receivers and nested modules within the right package (#2323, #2322) (#2361) | rule:tiada-baris-ledger |
| 830 | `9f69e478` | 1.6.3 | unchecked | P3 | fix(dart): link getter reads, enum-extension members and more type positions (#2338, #2327) (#2360) | rule:tiada-baris-ledger |
| 831 | `1b56cb19` | 1.6.3 | unchecked | P3 | fix(explore): find COBOL copybooks by name, with every include site (#2342) (#2358) | rule:tiada-baris-ledger |
| 832 | `8998697f` | 1.6.3 | unchecked | P3 | fix(vue,ts): link calls in Vue templates and in top-level destructuring (#2340) (#2357) | rule:tiada-baris-ledger |
| 833 | `a192df40` | 1.6.3 | unchecked | P3 | fix(telemetry): count late index uploads, treat usage as live ingest, purge before catch-up (#2333) (#2356) | rule:tiada-baris-ledger |
| 834 | `6c61dd74` | 1.6.3 | unchecked | P3 | fix(vbnet): link Shared fields and properties read through their class (#2305) (#2355) | rule:tiada-baris-ledger |
| 835 | `69ee3b9a` | 1.6.3 | unchecked | P3 | fix(ui): fall back past a port Windows refuses with EACCES, and say why (#2299) (#2353) | rule:tiada-baris-ledger |
| 836 | `26e8488a` | 1.6.3 | unchecked | P3 | fix(windows): the kernel-parity sweep loads the engine as file:// URLs (#2352) | rule:tiada-baris-ledger |
| 837 | `c9944147` | 1.6.3 | unchecked | P3 | fix(vbnet): resolve receiver calls by declared type; guard .NET names, bare calls and ties (#2351) | rule:tiada-baris-ledger |
| 838 | `355afc70` | 1.6.3 | unchecked | P3 | fix(csharp): walk field and property initializers; a constant never names a type (#2337) (#2348) | rule:tiada-baris-ledger |
| 839 | `0c7d0f7d` | 1.6.3 | unchecked | P3 | perf(resolution): remove the Python indexing regressions since 1.6.2 — graph byte-identical (#2332) (#2344) | rule:tiada-baris-ledger |
| 840 | `dea076fd` | 1.6.3 | unchecked | P3 | fix(mcp,extraction): exit a daemon whose install changed; never store a grammar-load failure (#2335, #2336) (#2346) | rule:tiada-baris-ledger |
| 841 | `511d86e9` | 1.6.3 | unchecked | P3 | fix(mcp): replace a daemon left running by an older install (#2335) (#2343) | rule:tiada-baris-ledger |
| 842 | `489b4749` | 1.6.3 | unchecked | P3 | fix(vbnet,csharp): index every Structure member; walk property bodies and VB initializers (#2345) | rule:tiada-baris-ledger |
