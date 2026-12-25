const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const { aggregate, compare, countLines, fileSizes, lintEntry, selected, unexpectedDiagnostics } = require('./check-rust-quality.cjs');
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Use invoke-verify.ps1');
const output = path.resolve(process.argv[2]);
fs.mkdirSync(output, { recursive: false });
const root = path.resolve(__dirname, '..');
const baseline = { version: 1, fileLimit: 500, files: { 'src/old.rs': 600 },
  lints: [{ file: 'src/old.rs', code: 'clippy::too_many_lines', site: 'same', measured: 120 }] };
const old = baseline.lints[0];
assert.deepEqual(compare([{ file: 'src/old.rs', lines: 600 }, { file: 'src/new.rs', lines: 500 }], [old], baseline), []);
assert.equal(compare([{ file: 'src/old.rs', lines: 601 }], [], baseline).length, 1);
assert.equal(compare([{ file: 'src/new.rs', lines: 501 }], [], baseline).length, 1);
assert.deepEqual(compare([], [{ ...old, measured: 119, line: 999 }], baseline), []);
assert.equal(compare([], [{ ...old, measured: 121 }], baseline).length, 1);
assert.equal(compare([], [{ ...old, site: 'new' }], baseline).length, 1);
assert.equal(compare([], [{ ...old, file: 'src/new.rs' }], baseline).length, 1);
assert.equal(compare([], [old, { ...old, line: 999 }], baseline).length, 1, 'duplicating an identical site must not reuse one exception twice');
assert.equal(aggregate([old, { ...old, line: 2 }]).length, 1);
assert.equal(aggregate([{ ...old, offset: 1 }, { ...old, offset: 20 }]).length, 2);
assert.equal(countLines('a\r\nb\r\n'), 2);
assert.equal(countLines(''), 0);

const discovery = path.join(output, 'discovery');
for (const directory of ['src', 'tests', 'integrations/telegram/src']) fs.mkdirSync(path.join(discovery, directory), { recursive: true });
assert.deepEqual(fileSizes(discovery), [], 'old isolated fixtures need no crates directory');
fs.mkdirSync(path.join(discovery, 'crates'));
assert.throws(() => fileSizes(discovery), /ENOENT/, 'a partial new workspace cannot silently skip crates');
for (const name of ['ainbox-domain', 'ainbox-application']) {
  const directory = path.join(discovery, 'crates', name, 'src');
  fs.mkdirSync(directory, { recursive: true });
  fs.writeFileSync(path.join(directory, 'lib.rs'), '// fixture\n'.repeat(501));
}
const discovered = fileSizes(discovery);
assert.deepEqual(discovered.map(item => item.file).sort(), ['crates/ainbox-application/src/lib.rs', 'crates/ainbox-domain/src/lib.rs']);
assert.equal(compare(discovered, [], { version: 1, fileLimit: 500, files: {}, lints: [] }).length, 2);
const actualFiles = fileSizes(root).map(item => item.file);
for (const name of ['ainbox-domain', 'ainbox-application']) assert.ok(actualFiles.includes(`crates/${name}/src/consumers.rs`));

const invoke = (name, source) => {
  const file = path.join(output, name + '.rs');
  fs.writeFileSync(file, source);
  const result = spawnSync('clippy-driver', [file, '--crate-name', name, '--edition', '2024', '--crate-type', 'lib',
    '--emit=metadata', '-o', path.join(output, name + '.rmeta'), '--error-format=json', '-W', 'warnings',
    ...selected.flatMap(lint => ['-W', lint])], { cwd: root, encoding: 'utf8',
    env: { ...process.env, CLIPPY_CONF_DIR: path.join(__dirname, 'rust-quality') } });
  if (result.error) throw result.error;
  fs.writeFileSync(path.join(output, name + '.jsonl'), result.stderr ?? '');
  return { status: result.status, messages: result.stderr.split(/\r?\n/).filter(Boolean).map(line => JSON.parse(line)) };
};
const good = invoke('quality_good', 'pub fn sum(a: u32, b: u32) -> u32 { a + b }\n');
assert.equal(good.status, 0);
assert.ok(!good.messages.some(message => selected.includes(message.code?.code)));
const long = 'pub fn long(mut a: u32) -> u32 {\n' + 'a = a.wrapping_add(1);\n'.repeat(105) + 'a\n}\n';
const nested = 'pub fn nested(a: [bool; 7]) -> u32 {\n' + Array.from({ length: 7 }, (_, i) => `if a[${i}] {\nstd::hint::black_box(${i});\n`).join('') + 'return 1;\n' + '}\n'.repeat(7) + '0\n}\n';
const arguments = 'pub fn arguments(a:u32,b:u32,c:u32,d:u32,e:u32,f:u32,g:u32,h:u32)->u32 { a+b+c+d+e+f+g+h }\n';
const bad = invoke('quality_bad', long + nested + arguments);
assert.equal(bad.status, 0, 'selected warnings are evaluated by the ratchet, not discarded');
for (const lint of selected) assert.ok(bad.messages.some(message => message.code?.code === lint), `real Clippy did not report ${lint}`);
assert.deepEqual(unexpectedDiagnostics(bad.messages), []);
const observed = aggregate(bad.messages.map(message => lintEntry(message)).filter(Boolean));
assert.equal(compare([], observed, { version: 1, fileLimit: 500, files: {}, lints: [] }).length, observed.length);
assert.deepEqual(compare([], observed, { version: 1, fileLimit: 500, files: {}, lints: observed }), []);
// Non-selected warnings must remain errors, so the baseline cannot hide ordinary regressions.
const ordinary = invoke('quality_error', 'pub fn bad() { let unused = 1; }\n');
assert.ok(unexpectedDiagnostics(ordinary.messages).some(message => message.code?.code === 'unused_variables'));
const broken = invoke('quality_parse_error', 'pub fn broken( {');
assert.notEqual(broken.status, 0);
fs.writeFileSync(path.join(output, 'receipt.json'), JSON.stringify({ status: 'passed',
  actualClippyLints: selected, rejectsNewSitesAndGrowth: true, acceptsUnchangedOrReducedBudgets: true,
  lineMovementDoesNotGrantNewBudget: true, deduplicatesTargets: true, ordinaryWarningAndParseErrorFail: true }, null, 2));
console.log('Rust quality fixtures passed');
