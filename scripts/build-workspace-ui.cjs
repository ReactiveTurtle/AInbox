// Local staged UI build. Embeds an existing helper's absolute path, never credentials.
const fs = require('node:fs');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Use invoke-verify.ps1');
const root = path.resolve(__dirname, '..');
const helper = fs.realpathSync(path.join(root, 'scripts/open-settings.ps1'));
const cli = path.join(root, 'web/node_modules/@angular/cli/bin/ng.js');
const output = process.argv[2] ?? 'dist/access-verify';
if (!/^dist[\/][a-zA-Z0-9_-]+$/.test(output)) throw new Error('Choose a staged directory under web/dist');
const result = spawnSync(process.execPath, [cli, 'build', '--output-path', output,
  '--define', `AINBOX_LOCAL_ACCESS_SCRIPT=${JSON.stringify(helper)}`], { cwd: path.join(root, 'web'), stdio: 'inherit', shell: false });
if (result.error) throw result.error;
process.exitCode = result.status ?? 1;
