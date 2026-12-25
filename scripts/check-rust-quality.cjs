// Dev-only ratchet around real Clippy diagnostics. Never invoked by the service.
const fs = require('node:fs');
const path = require('node:path');
const { createHash } = require('node:crypto');
const { spawnSync } = require('node:child_process');
const root = path.resolve(__dirname, '..');
const baselinePath = path.join(__dirname, 'rust-quality/baseline.json');
const selected = ['clippy::too_many_lines', 'clippy::excessive_nesting', 'clippy::too_many_arguments'];
const fileLimit = 500;
const normalize = value => value.replaceAll('\\', '/');
const hash = value => createHash('sha256').update(value).digest('hex');
const countLines = text => text === '' ? 0 : text.replace(/\r\n/g, '\n').replace(/\n$/, '').split('\n').length;

function files(directory, prefix = '') {
  return fs.readdirSync(directory, { withFileTypes: true }).flatMap(entry => {
    if (entry.isSymbolicLink()) throw new Error('Quality scan refuses symlinks');
    const relative = prefix + entry.name;
    return entry.isDirectory() ? files(path.join(directory, entry.name), relative + '/')
      : entry.name.endsWith('.rs') ? [relative] : [];
  });
}
function fileSizes(project = root) {
  const crates = ['crates/ainbox-domain/src', 'crates/ainbox-application/src'];
  // Old isolated fixtures may have no crates directory; a partial workspace must fail closed.
  const extra = fs.existsSync(path.join(project, 'crates')) ? crates : [];
  return ['src', 'tests', 'integrations/telegram/src', ...extra].flatMap(relative =>
    files(path.join(project, relative)).map(file => {
      const name = relative + '/' + file;
      return { file: name, lines: countLines(fs.readFileSync(path.join(project, name), 'utf8')) };
    }));
}
function lintEntry(message, project = root) {
  const code = message.code?.code;
  if (!selected.includes(code)) return null;
  const span = message.spans.find(span => span.is_primary);
  if (!span) throw new Error('Selected lint has no primary source span');
  const file = normalize(path.relative(project, path.resolve(project, span.file_name)));
  if (file.startsWith('../') || path.isAbsolute(file)) throw new Error('Selected diagnostic is outside project');
  const bytes = fs.readFileSync(path.join(project, file));
  // Hash source identity, not line numbers: moving unchanged code must not reset its budget.
  const site = hash(bytes.subarray(span.byte_start, span.byte_end).toString('utf8').replace(/\r\n/g, '\n'));
  const measured = code === 'clippy::excessive_nesting' ? 1 : Number(message.message.match(/\((\d+)\/\d+\)/)?.[1]);
  if (!Number.isSafeInteger(measured) || measured < 1) throw new Error('Unknown Clippy diagnostic format');
  return { file, code, site, measured, line: span.line_start, offset: span.byte_start };
}
function aggregate(entries) {
  const groups = new Map();
  for (const entry of entries) {
    const key = `${entry.file}|${entry.code}|${entry.site}|${entry.offset}`;
    const previous = groups.get(key);
    if (previous && previous.measured !== entry.measured) throw new Error('Conflicting Clippy diagnostics');
    // cargo checks lib/test and integration targets: identical source diagnostics are one site.
    groups.set(key, entry);
  }
  return [...groups.values()].map(({ offset, ...entry }) => entry)
    .sort((a, b) => JSON.stringify(a).localeCompare(JSON.stringify(b)));
}
function compare(currentFiles, currentLints, baseline) {
  if (baseline.version !== 1 || baseline.fileLimit !== fileLimit) throw new Error('Unknown quality baseline');
  const failures = [];
  for (const current of currentFiles) {
    const allowed = baseline.files[current.file] ?? fileLimit;
    if (current.lines > Math.max(fileLimit, allowed)) failures.push(`${current.file}: ${current.lines} lines, budget ${allowed}`);
  }
  const allowed = new Map();
  for (const entry of baseline.lints) {
    const key = `${entry.file}|${entry.code}|${entry.site}`;
    allowed.set(key, [...(allowed.get(key) ?? []), entry].sort((a, b) => a.measured - b.measured));
  }
  for (const entry of [...currentLints].sort((a, b) => b.measured - a.measured)) {
    const known = allowed.get(`${entry.file}|${entry.code}|${entry.site}`)?.pop();
    if (!known || entry.measured > known.measured) failures.push(`${entry.file}:${entry.line}: ${entry.code}, measured ${entry.measured}${known ? ` > ${known.measured}` : ' (new site)'}`);
  }
  return failures;
}
function runClippy(output) {
  const result = spawnSync('cargo', ['clippy', '--offline', '--workspace', '--all-targets', '--locked', '--message-format=json', '--',
    '-W', 'warnings', ...selected.flatMap(lint => ['-W', lint])], {
    cwd: root, encoding: 'utf8', maxBuffer: 64 * 1024 * 1024,
    env: { ...process.env, CLIPPY_CONF_DIR: path.join(__dirname, 'rust-quality') },
  });
  fs.writeFileSync(path.join(output, 'clippy.jsonl'), result.stdout ?? '');
  fs.writeFileSync(path.join(output, 'clippy.stderr.log'), result.stderr ?? '');
  if (result.error) throw result.error;
  const messages = (result.stdout ?? '').split(/\r?\n/).filter(Boolean).map(line => JSON.parse(line));
  const buildFinished = messages.some(message => message.reason === 'build-finished' && message.success === true);
  if (result.status !== 0 || !buildFinished) throw new Error('Real Clippy failed; inspect saved diagnostics');
  if (unexpectedDiagnostics(messages.map(message => message.message).filter(Boolean)).length)
    throw new Error('Non-baselined compiler/Clippy warning; inspect saved diagnostics');
  return aggregate(messages.filter(message => message.reason === 'compiler-message')
    .map(message => lintEntry(message.message)).filter(Boolean));
}

function unexpectedDiagnostics(messages) {
  return messages.filter(message => ['warning', 'error'].includes(message.level) && !selected.includes(message.code?.code)
    && !(!message.code && message.spans?.length === 0 && /^\d+ warnings? emitted$/.test(message.message)));
}

function main() {
  if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Use invoke-verify.ps1');
  const [outputArg, mode] = process.argv.slice(2);
  if (!outputArg || (mode && mode !== '--write-initial-baseline')) throw new Error('Expected evidence directory and optional first-baseline flag');
  const output = path.resolve(outputArg);
  fs.mkdirSync(output, { recursive: true });
  const currentFiles = fileSizes();
  const currentLints = runClippy(output);
  if (mode === '--write-initial-baseline') {
    // Explicit, one-time adoption only. Never refresh an existing baseline automatically.
    fs.writeFileSync(baselinePath, JSON.stringify({ version: 1, fileLimit,
      files: Object.fromEntries(currentFiles.filter(entry => entry.lines > fileLimit).map(entry => [entry.file, entry.lines])),
      lints: currentLints }, null, 2) + '\n', { flag: 'wx' });
  }
  const baseline = JSON.parse(fs.readFileSync(baselinePath, 'utf8'));
  const failures = compare(currentFiles, currentLints, baseline);
  const report = { status: failures.length ? 'failed' : 'passed', fileCount: currentFiles.length,
    oversizedFiles: currentFiles.filter(entry => entry.lines > fileLimit), existingLintSites: currentLints, failures };
  fs.writeFileSync(path.join(output, 'quality.json'), JSON.stringify(report, null, 2));
  console.log(`Rust quality: ${report.status}; ${report.fileCount} files, ${report.oversizedFiles.length} existing large files, ${currentLints.length} lint sites`);
  for (const failure of failures) console.error(failure);
  if (failures.length) process.exitCode = 1;
}
module.exports = { aggregate, compare, countLines, fileSizes, lintEntry, selected, unexpectedDiagnostics };
if (require.main === module) {
  try { main(); } catch (error) { console.error(error.message); process.exitCode = 1; }
}
