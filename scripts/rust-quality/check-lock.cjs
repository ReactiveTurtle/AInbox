// Compare the authorized pre-change lock to the resolved lock, including dependency edges.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const packages = file => fs.readFileSync(file, 'utf8').replaceAll('\r\n', '\n').split(/^\[\[package\]\]\n/m).slice(1).map(block => ({
  name: block.match(/^name = "([^"]+)"/m)[1], version: block.match(/^version = "([^"]+)"/m)[1],
  source: block.match(/^source = "([^"]+)"/m)?.[1] ?? null,
  checksum: block.match(/^checksum = "([^"]+)"/m)?.[1] ?? null,
  dependencies: [...(block.match(/^dependencies = \[\n([\s\S]*?)\n\]/m)?.[1] ?? '').matchAll(/"([^"]+)"/g)].map(match => match[1]),
}));
const [oldPath, newPath, output] = process.argv.slice(2);
const old = packages(oldPath), current = packages(newPath);
function canonical(entry, all) {
  return { ...entry, dependencies: entry.dependencies.map(dependency => {
    const [name, version] = dependency.split(' ');
    if (version) return dependency;
    const targets = all.filter(item => item.name === name);
    assert.equal(targets.length, 1, 'ambiguous lock dependency');
    return `${name} ${targets[0].version}`;
  }).filter(dependency => !(entry.name === 'ainbox' && dependency === 'arch-lint 0.13.1')).sort() };
}
for (const before of old) {
  const after = current.find(entry => entry.name === before.name && entry.version === before.version && entry.source === before.source);
  assert.ok(after, `existing package removed or upgraded: ${before.name}`);
  assert.deepEqual(canonical(after, current), canonical(before, old), `existing package/edge changed: ${before.name}`);
}
const added = current.filter(entry => !old.some(item => item.name === entry.name && item.version === entry.version));
fs.writeFileSync(output, JSON.stringify({ status: 'passed-existing-packages-and-edges-preserved', existingPackages: old.length,
  addedPackages: added.map(entry => `${entry.name}@${entry.version}`), rootException: 'approved arch-lint dev dependency only' }, null, 2));
console.log(`Lock preservation passed: ${old.length} existing packages/edges; ${added.length} additions`);
