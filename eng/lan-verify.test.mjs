import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import {
  existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync,
} from 'node:fs';
import { createServer } from 'node:net';
import { delimiter, dirname, join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import {
  findAgent, macScript, packHead, parseOptions, planTargets, remotePayload, resolveAtlasDir,
  sanitizeOutput, summarizeOutput, windowsScript,
} from './lan-verify.mjs';

const root = fileURLToPath(new URL('../', import.meta.url));
const cli = fileURLToPath(new URL('./lan-verify.mjs', import.meta.url));
const revision = 'a'.repeat(40);
const checkout = 'verification-fixture';
const pwsh = process.env.LAN_VERIFY_TEST_PWSH || (
  spawnSync('pwsh', ['-NoProfile', '-NonInteractive', '-Command', 'exit 0']).status === 0 ? 'pwsh' : null
);

function fixture(t) {
  // Keep disposable repositories and sockets in the project, even when TMPDIR is outside it.
  const directory = mkdtempSync(join(root, '.lan-verify-test-'));
  t.after(() => rmSync(directory, { force: true, recursive: true }));
  return directory;
}

function invoke(program, args, options) {
  const result = spawnSync(program, args, { encoding: 'utf8', ...options });
  assert.ifError(result.error);
  return result;
}

function git(cwd, ...args) {
  const result = invoke('git', args, { cwd });
  assert.equal(result.status, 0, result.stderr);
  return result.stdout.trim();
}

function initRepo(directory) {
  git(directory, 'init', '--quiet');
  writeFileSync(join(directory, '.gitignore'), '/target/\n');
  writeFileSync(join(directory, 'snapshot.txt'), 'committed snapshot');
  git(directory, 'add', '.gitignore', 'snapshot.txt');
  git(directory, '-c', 'user.name=Fixture', '-c', 'user.email=fixture',
    '-c', 'commit.gpgsign=false', 'commit', '--quiet', '-m', 'fixture');
  return git(directory, 'rev-parse', 'HEAD');
}

function runCliAsync(args, cwd, env) {
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [cli, ...args], { cwd, env, stdio: ['ignore', 'pipe', 'pipe'] });
    let stdout = '';
    let stderr = '';
    child.stdout.setEncoding('utf8').on('data', (chunk) => { stdout += chunk; });
    child.stderr.setEncoding('utf8').on('data', (chunk) => { stderr += chunk; });
    child.once('error', reject);
    child.once('close', (status) => resolve({ status, stdout, stderr }));
  });
}

// Exact parser and lane assignment contract.
test('options and plan: default lanes, split engines, single-slot suites and custom override', () => {
  const split = planTargets(parseOptions(['--slot', 'both']));
  assert.deepEqual(split.map(({ label, suite }) => [label, suite]), [
    ['windows/0', 'std+lite'], ['windows/1', 'v8'], ['macos/0', 'std+lite'], ['macos/1', 'v8'],
  ]);
  assert.deepEqual(planTargets(parseOptions([])).map(({ suite }) => suite), ['std', 'std']);
  assert.ok(split[0].commands.some((args) => args.includes('./target/debug/vjs-lite.exe')));
  assert.ok(split[2].commands.some((args) => args.includes('./target/debug/vjs-lite')));
  assert.deepEqual(split[1].commands[0], ['cargo', 'test', '--locked', '-p', 'vaeljs-core',
    '--test', 'core_suite', '--', 'fs::']);
  const [fs] = planTargets(parseOptions(['--os=macos', '--slot=1', '--suite=fs']));
  assert.equal(fs.label, 'macos/1');
  assert.ok(fs.commands.at(-1).includes('tests/js/shared/fs_acl.test.js'));
  const [smoke] = planTargets(parseOptions(['--os=windows', '--suite=smoke']));
  assert.deepEqual(smoke.commands[0], ['cargo', 'check', '--locked', '-p', 'vaeljs-std',
    '--no-default-features', '--features', 'fs', '--tests']);
  const [custom] = planTargets(parseOptions(['--os=windows', '--cmd=exit 42']));
  assert.equal(custom.suite, 'custom');
  assert.deepEqual(custom.commands, []);
});

test('options: rejects unknown flags, missing values, traversal and incompatible selections', () => {
  for (const args of [
    ['--unknown'], ['positional'], ['--os'], ['--os=linux'], ['--slot=2'], ['--suite=constructor'],
    ['--checkout-dir=../elsewhere'], ['--checkout-dir=branch;echo'], ['--checkout-dir=CON'],
    ['--atlas-dir='], ['--cmd= '], ['--cmd=\0'], ['--cmd=' + 'a'.repeat(8193)],
    ['--slot=both', '--suite=v8'],
  ]) assert.throws(() => parseOptions(args), Error);
  for (const suite of ['std', 'lite']) {
    assert.throws(() => parseOptions(['--slot', 'both', '--suite', suite]), /omit --suite/);
  }
});

test('dry run checks dirt and ignores a missing inventory without showing custom commands', (t) => {
  const repo = fixture(t);
  const sha = initRepo(repo);
  const args = [cli, '--dry-run', '--atlas-dir', join(repo, 'not-installed')];
  const run = (...extra) => invoke(process.execPath, [...args, ...extra], { cwd: repo });
  assert.equal(run().status, 0);
  writeFileSync(join(repo, 'uncommitted'), 'private fixture');
  const refused = run();
  assert.equal(refused.status, 1);
  assert.match(refused.stderr, /worktree is dirty/);
  assert.doesNotMatch(refused.stderr, /uncommitted/);
  const allowed = run('--allow-dirty', '--cmd=exit 42');
  assert.equal(allowed.status, 0, allowed.stderr);
  assert.match(allowed.stdout, new RegExp(sha));
  assert.match(allowed.stdout, /windows\/0 +custom/);
  assert.doesNotMatch(allowed.stdout, /exit 42|not-installed|uncommitted/);
  assert.equal(allowed.stderr, '');
});

test('bundle contains one committed HEAD; a mismatched snapshot is refused', (t) => {
  const directory = fixture(t);
  const sha = initRepo(directory);
  writeFileSync(join(directory, 'snapshot.txt'), 'dirty version');
  const bundle = join(directory, 'snapshot.bundle');
  packHead(directory, sha, bundle);
  assert.equal(git(directory, 'bundle', 'list-heads', bundle), `${sha} HEAD`);
  assert.throws(() => packHead(directory, revision, bundle), /HEAD changed/);
});

test('Atlas resolution honors overrides and finds the main checkout sibling from a linked worktree', (t) => {
  const directory = fixture(t);
  const main = join(directory, 'main');
  const linked = join(directory, 'trees', 'linked');
  mkdirSync(main);
  initRepo(main);
  git(main, 'worktree', 'add', '--quiet', '--detach', linked, 'HEAD');
  const atlas = join(directory, 'atlas');
  const sibling = join(dirname(linked), 'atlas');
  const installInventory = (dir) => {
    const vars = join(dir, 'eng', 'vars');
    mkdirSync(vars, { recursive: true });
    writeFileSync(join(vars, 'index.ts'), '');
  };
  installInventory(atlas);
  assert.equal(resolveAtlasDir(linked, linked), atlas);
  installInventory(sibling);
  assert.equal(resolveAtlasDir(linked, linked), sibling);
  assert.equal(resolveAtlasDir(linked, linked, undefined, 'workspace'), join(linked, 'workspace', 'atlas'));
  assert.equal(resolveAtlasDir(linked, linked, 'override', 'workspace'), join(linked, 'override'));
});

test('redaction removes IPv4, IPv6, FQDNs, aliases, user names and both home path styles', () => {
  const overlay = ['fixture-node', 'example', 'ts', 'net'].join('.');
  const domain = ['other-runner', 'example', 'invalid'].join('.');
  const ipv4 = [192, 0, 2, 22].join('.');
  const ipv6 = ['2001', 'db8', '', '1'].join(':');
  const username = 'Fixture+User';
  const driveHome = `C:\\Users\\${username}`;
  const unixHome = ['', 'Users', username].join('/');
  const raw = [
    `\x1b[31m${username}@${overlay}\x1b[0m: ${ipv4}:22 [${ipv6}]:22`,
    `${domain}: TCP:${ipv4} ${overlay.split('.')[0]} ${username.toUpperCase()}`,
    `${driveHome}\\repo ${driveHome.replaceAll('\\', '/')}/repo ${unixHome}/repo`,
    `matches::failed_case`,
  ].join('\n');
  const output = sanitizeOutput(raw, [username, overlay, overlay.split('.')[0], driveHome, unixHome]);
  for (const secret of [overlay, domain, ipv4, ipv6, username, overlay.split('.')[0], driveHome, unixHome]) {
    assert.ok(!output.toLowerCase().includes(secret.toLowerCase()));
  }
  assert.doesNotMatch(output, /\x1b/);
  assert.match(output, /matches::failed_case/);
  assert.equal(sanitizeOutput('C:\\Users\\someone /Users/another'), '[home] [home]');
  assert.equal(sanitizeOutput(`name x${'.'.repeat(5000)}:`), `name x${'.'.repeat(5000)}:`);
});

test('redaction preserves diagnostic filenames while removing addresses and home folders', () => {
  const diagnostic = '--> vaeljs-std/src/fs/acl/macos.rs:14:29 eng/lan-verify.mjs Cargo.toml tests/js/shared/fs.test.js';
  const route = ['fixture', 'node'].join('@');
  const hosts = [['overlay', 'example', 'ts', 'net'], ['runner', 'local'], ['runner', 'lan']]
    .map((labels) => labels.join('.')).join(' ');
  const addresses = `${[192, 0, 2, 22].join('.')} [${['2001', 'db8', '', '42'].join(':')}]`;
  const homes = [['', 'Users', 'alice'].join('/'), ['', 'home', 'alice'].join('/'), ['C:', 'Users', 'alice'].join('\\')];
  const input = `${diagnostic}\n${route} ${hosts} ${addresses} ${homes.join(' ')}`;
  assert.equal(sanitizeOutput(input),
    `${diagnostic}\n[address] [address] [address] [address] [address] [[address]] [home] [home] [home]`);
  const configuredHost = ['runner', 'rs'].join('.');
  assert.equal(sanitizeOutput(configuredHost, [configuredHost]), '[redacted]');
});

test('wrappers check HEAD, use pinned Rust, and keep custom code out of the outer shell', () => {
  const custom = 'echo \'$HOME\' "$(printf changed)" ; exit 42';
  const [windows, mac] = planTargets(parseOptions(['--cmd', custom]));
  const ps = windowsScript(checkout, revision, windows);
  const bash = macScript(checkout, revision, mac);
  for (const script of [ps, bash]) {
    assert.match(script, /--untracked-files=all/);
    assert.match(script, /checkout --quiet -f --detach FETCH_HEAD/);
    assert.ok(script.includes(revision));
    assert.doesNotMatch(script, /printf changed/);
  }
  assert.match(ps, /vswhere\.exe/);
  assert.match(ps, /'2022', '2019'/);
  assert.match(ps, /MSVC vcvars64\.bat not found/);
  assert.match(ps, /finally \{/);
  assert.ok(ps.includes(`..\\${checkout}.lock\\run.cmd`));
  const data = [...ps.matchAll(/FromBase64String\('([A-Za-z0-9+/=]+)'\)/g)]
    .map(([, value]) => Buffer.from(value, 'base64').toString('utf8'));
  assert.match(data[0], /call "%LAN_VCVARS%" >nul\r\nif errorlevel 1/);
  assert.match(data[1], /mise exec 'rust@1\.100\.0'/);
  assert.match(data[1], /'rustc' '-vV'/);
  assert.ok(data[2].includes(custom));
  assert.match(bash, /trap .*head\.bundle.* EXIT/);
  assert.match(bash, /TMPDIR="\$CARGO_TARGET_DIR\/lan-tmp"/);
  assert.match(bash, /\/usr\/local\/bin\/mise/);
  assert.match(bash, /exec 'rust@1\.100\.0'/);
  assert.ok(bash.includes(Buffer.from(custom).toString('base64')));
  const payload = remotePayload(checkout, revision, windows);
  assert.equal(payload.script, ps);
  assert.equal(payload.command, 'powershell.exe -NoProfile -NonInteractive -InputFormat None '
    + `-ExecutionPolicy Bypass -File ${checkout}.lock\\runner.ps1`);
  for (const command of [payload.lockCommand, payload.cleanupCommand]) {
    assert.match(command, /^powershell\.exe -NoProfile -NonInteractive -InputFormat None -EncodedCommand /);
    assert.ok(command.length < 8191);
    const encoded = command.split(' ').at(-1);
    assert.doesNotMatch(Buffer.from(encoded, 'base64').toString('utf16le'), /OpenStandardInput|ReadToEnd/);
  }
  assert.throws(() => macScript('../path', revision, mac), /invalid checkout/);
  assert.throws(() => windowsScript(checkout, 'not a SHA', windows), /invalid checkout/);
});

// Exact wire-format parsing: Rust libtest and both vjs engines' CLI TAP footer.
test('counts aggregate Cargo and vjs runs without counting TAP assertions twice', () => {
  assert.deepEqual(summarizeOutput([
    'test fs::copies ... FAILED',
    'test result: FAILED. 11 passed; 1 failed; 2 ignored; 0 measured; 17 filtered out; finished in 0.02s',
    'test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out',
    'not ok 1 - fs callbacks preserve error paths',
    'ok 2 - fs callbacks return contents',
    '# 2 selected file(s): 3 test(s): 1 passed, 1 failed, 1 pending, 2 unhandled, 0 unsettled; 1 file(s) failed',
  ]), {
    reports: 3, passed: 15, failed: 2, skipped: 2,
    pending: 1, unhandled: 2, unsettled: 0, filesFailed: 1,
    failures: ['fs::copies', 'fs callbacks preserve error paths'],
  });
  assert.deepEqual(summarizeOutput(['Finished `dev` profile']), {
    reports: 0, passed: 0, failed: 0, skipped: 0, failures: [],
  });
});

test('macOS Bash wrapper syncs a real bundle, preserves warm target, and refuses dirty or wrong SHA', {
  skip: process.platform !== 'linux' || existsSync('/usr/local/bin/mise'),
}, (t) => {
  const directory = fixture(t);
  const source = join(directory, 'source');
  const home = join(directory, 'runner home');
  const bin = join(directory, 'bin');
  for (const path of [source, home, bin]) mkdirSync(path);
  const sha = initRepo(source);
  const bundle = join(directory, 'head.bundle');
  packHead(source, sha, bundle);
  writeFileSync(join(bin, 'mise'), `#!/bin/sh
set -eu
[ "$1 $2 $3" = 'exec rust@1.100.0 --' ]
[ "$TMPDIR" = "$PWD/target/lan-tmp" ]
[ -d "$TMPDIR" ]
`, { mode: 0o700 });
  const [lane] = planTargets(parseOptions(['--os=macos']));
  const remote = (wanted = sha) => invoke('bash', ['-c', macScript(checkout, wanted, lane)], {
    env: { ...process.env, HOME: home, PATH: `${bin}${delimiter}${process.env.PATH}` },
    input: readFileSync(bundle),
  });
  const remoteRepo = join(home, checkout);
  const lock = join(home, `${checkout}.lock`);
  const first = remote();
  assert.equal(first.status, 0, first.stderr);
  assert.equal(git(remoteRepo, 'rev-parse', 'HEAD'), sha);
  assert.ok(!existsSync(lock));
  const warm = join(remoteRepo, 'target', 'warm');
  writeFileSync(warm, 'warm artifact');
  const refreshed = remote();
  assert.equal(refreshed.status, 0, refreshed.stderr);
  assert.equal(readFileSync(warm, 'utf8'), 'warm artifact');
  const wrong = remote(revision);
  assert.notEqual(wrong.status, 0);
  assert.match(wrong.stderr, /Bundle revision mismatch/);
  assert.equal(git(remoteRepo, 'rev-parse', 'HEAD'), sha);
  writeFileSync(join(remoteRepo, 'snapshot.txt'), 'local modification');
  const dirty = remote();
  assert.notEqual(dirty.status, 0);
  assert.match(dirty.stderr, /Remote checkout is dirty/);
  assert.equal(readFileSync(join(remoteRepo, 'snapshot.txt'), 'utf8'), 'local modification');
  assert.ok(!existsSync(lock));
});

// cmd and Visual Studio are fixtures, not a substitute for native MSVC verification.
test('Windows lock and runner verify a real bundle, preserve warm target, and clean up on failure', {
  skip: process.platform !== 'linux' || (!pwsh && 'PowerShell is not available'),
  timeout: 20_000,
}, (t) => {
  const directory = fixture(t);
  const source = join(directory, 'source');
  const home = join(directory, 'runner home');
  const bin = join(directory, 'bin');
  const programFiles = join(directory, 'program files');
  for (const path of [source, home, bin, programFiles]) mkdirSync(path);
  const sha = initRepo(source);
  const bundle = join(directory, 'head.bundle');
  packHead(source, sha, bundle);
  const [lane] = planTargets(parseOptions(['--os=windows']));
  const runPowerShell = (args) => invoke(pwsh, args, {
    cwd: home,
    env: {
      ...process.env, HOME: home, PATH: `${bin}${delimiter}${process.env.PATH}`, ProgramFiles: programFiles,
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  const lock = join(home, `${checkout}.lock`);
  const remoteRepo = join(home, checkout);
  const lockArgs = remotePayload(checkout, sha, lane).lockCommand.split(' ').slice(1);
  const acquire = () => {
    const result = runPowerShell(lockArgs);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout.trim(), 'LAN_VERIFY_LOCKED');
  };
  const remote = (wanted = sha) => {
    acquire();
    writeFileSync(join(lock, 'head.bundle'), readFileSync(bundle));
    const payload = remotePayload(checkout, wanted, lane);
    const runner = join(lock, 'runner.ps1');
    writeFileSync(runner, payload.script);
    const args = payload.command.split(' ').slice(1);
    // PowerShell is real; translate only the Windows path separator for the Linux fixture.
    args[args.length - 1] = args.at(-1).replaceAll('\\', '/');
    const result = runPowerShell(args);
    assert.equal(result.stdout.trim(), 'LAN_VERIFY_STARTED', result.stderr);
    assert.ok(!existsSync(lock));
    return result;
  };
  const missing = remote();
  assert.equal(missing.status, 1);
  assert.match(missing.stderr, /MSVC vcvars64\.bat not found/);
  assert.equal(git(remoteRepo, 'rev-parse', 'HEAD'), sha);

  acquire();
  const sentinel = join(lock, 'existing');
  writeFileSync(sentinel, 'another attempt');
  const busy = runPowerShell(lockArgs);
  assert.notEqual(busy.status, 0);
  assert.equal(busy.stdout, '');
  assert.match(busy.stderr, /Cannot acquire checkout lock/);
  assert.equal(readFileSync(sentinel, 'utf8'), 'another attempt');
  const acquireScript = Buffer.from(lockArgs.at(-1), 'base64').toString('utf16le');
  // Simulate both contenders passing New-Item's existence check.
  const raced = runPowerShell([...lockArgs.slice(0, -1), Buffer.from(
    `function New-Item {}\n${acquireScript}`, 'utf16le',
  ).toString('base64')]);
  assert.notEqual(raced.status, 0);
  assert.equal(raced.stdout, '');
  assert.match(raced.stderr, /Cannot acquire checkout lock/);
  const { cleanupCommand } = remotePayload(checkout, sha, lane);
  const cleanup = runPowerShell(cleanupCommand.split(' ').slice(1));
  assert.equal(cleanup.status, 0, cleanup.stderr);
  assert.ok(!existsSync(lock));
  assert.equal(git(remoteRepo, 'rev-parse', 'HEAD'), sha);
  const build = join(programFiles, 'Microsoft Visual Studio', '2022', 'BuildTools', 'VC', 'Auxiliary', 'Build');
  mkdirSync(build, { recursive: true });
  writeFileSync(join(build, 'vcvars64.bat'), '');
  writeFileSync(join(bin, 'cmd.exe'), `#!/bin/sh
set -eu
test -f "$LAN_VCVARS"
test -f "../${checkout}.lock/run.cmd"
test ! -e "../${checkout}.lock/head.bundle"
test "$CARGO_TARGET_DIR" = "$PWD/target"
test -f target/warm
exit 0
`, { mode: 0o700 });
  const warm = join(remoteRepo, 'target', 'warm');
  mkdirSync(dirname(warm));
  writeFileSync(warm, 'warm artifact');
  const refreshed = remote();
  assert.equal(refreshed.status, 0, refreshed.stderr);
  assert.equal(readFileSync(warm, 'utf8'), 'warm artifact');
  writeFileSync(join(bin, 'cmd.exe'), '#!/bin/sh\nexit 37\n', { mode: 0o700 });
  const executed = remote();
  assert.equal(executed.status, 37, executed.stderr);
  const wrong = remote(revision);
  assert.notEqual(wrong.status, 0);
  assert.match(wrong.stderr, /Bundle revision mismatch/);
  assert.equal(git(remoteRepo, 'rev-parse', 'HEAD'), sha);
  git(remoteRepo, 'config', '--local', '--unset', 'lan-verify.managed');
  const unmanaged = remote();
  assert.notEqual(unmanaged.status, 0);
  assert.match(unmanaged.stderr, /Remote checkout is not managed/);
  git(remoteRepo, 'config', '--local', 'lan-verify.managed', 'true');
  writeFileSync(join(remoteRepo, 'snapshot.txt'), 'local modification');
  const dirty = remote();
  assert.notEqual(dirty.status, 0);
  assert.match(dirty.stderr, /Remote checkout is dirty/);
  assert.equal(readFileSync(join(remoteRepo, 'snapshot.txt'), 'utf8'), 'local modification');
});

test('generated PowerShell custom.ps1 reports cmdlet failure, success, native status, and explicit exit', {
  skip: !pwsh && 'PowerShell is not available',
}, (t) => {
  const directory = fixture(t);
  for (const [script, status] of [
    ['Write-Error "fixture failure"', 1],
    ['Write-Output "ok"', 0],
    ['& (Get-Process -Id $PID).Path -NoProfile -NonInteractive -Command "exit 23"', 23],
    ['exit 37', 37],
  ]) {
    const [lane] = planTargets(parseOptions(['--os=windows', '--cmd', script]));
    // Run the generated file-writing statement, then run the actual file with -File.
    const writer = windowsScript(checkout, revision, lane).split('\n')
      .find((line) => line.includes("Join-Path $lock 'custom.ps1'"));
    assert.ok(writer);
    const result = invoke(pwsh, ['-NoProfile', '-NonInteractive', '-Command', `$lock = (Get-Location).Path; ${writer}`],
      { cwd: directory });
    assert.equal(result.status, 0, result.stderr);
    const custom = invoke(pwsh, ['-NoProfile', '-NonInteractive', '-File', join(directory, 'custom.ps1')]);
    assert.equal(custom.status, status, `${script}: ${custom.stderr}`);
    if (status === 1) assert.match(custom.stderr, /fixture failure/);
    if (status === 0) assert.equal(custom.stdout.trim(), 'ok');
  }
});

test('mock SSH and SFTP verify LAN-first routing, private config, Windows handoff and cleanup', {
  skip: process.platform === 'win32',
}, async (t) => {
  const directory = fixture(t);
  const repo = join(directory, 'repo');
  const atlas = join(directory, 'atlas');
  const vars = join(atlas, 'eng', 'vars');
  const bin = join(directory, 'bin');
  const runtime = join(directory, 'r');
  for (const path of [repo, vars, bin, join(runtime, 'gcr')]) mkdirSync(path, { recursive: true });
  const socket = join(runtime, 'gcr', 'ssh');
  const server = createServer();
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(socket, resolve);
  });
  t.after(() => new Promise((resolve) => server.close(() => resolve())));
  assert.equal(findAgent({ XDG_RUNTIME_DIR: runtime, SSH_AUTH_SOCK: repo }), socket);
  const sha = initRepo(repo);
  const user = 'fixture-user';
  const hostname = ['fixture-node', 'example', 'invalid'].join('.');
  const lanIp = [192, 0, 2, 42].join('.');
  const target = { hostname, user, lanIp, sshTarget: `${user}@${hostname}:2222`, arch: 'x86_64' };
  writeFileSync(join(vars, 'index.ts'), `
export function requireHosts() {
  const target = ${JSON.stringify(target)};
  target.sshTarget = process.env.MOCK_SSH_TARGET ?? target.sshTarget;
  return { macosTest: target, windowsTest: target, testRunners: { macos: [target], windows: [target] } };
}
export function lanSshTarget(host: {user: string; lanIp: string}) {
  return host.user + '@' + host.lanIp;
}
`);
  for (const program of ['ssh', 'sftp']) {
    writeFileSync(join(bin, program), `#!/bin/sh
exec "$MOCK_SSH_RUNTIME" "$MOCK_SSH_SCRIPT" ${program} "$@"
`, { mode: 0o700 });
  }
  const script = join(bin, 'transport.mjs');
  const log = join(directory, 'transport.jsonl');
  writeFileSync(script, `
import { appendFileSync, fstatSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';
const [program, ...argv] = process.argv.slice(2);
const config = join(process.cwd(), argv[argv.indexOf('-F') + 1]);
const content = readFileSync(config, 'utf8');
const command = argv.at(-1);
const control = command.includes('-EncodedCommand ')
  ? Buffer.from(command.split(' ').at(-1), 'base64').toString('utf16le') : '';
const stage = program === 'sftp' ? 'upload' : control.includes('New-Item') ? 'lock'
  : control.includes('Remove-Item') ? 'cleanup' : 'run';
const batch = stage === 'upload' ? readFileSync(argv[1], 'utf8') : undefined;
const uploads = batch?.trimEnd().split('\\n').map((line) => {
  const [, local, remote] = line.split(' ');
  return { remote, data: readFileSync(local).toString('base64') };
});
const stdin = fstatSync(0).isCharacterDevice() ? 'ignored' : readFileSync(0).toString('base64');
appendFileSync(process.env.MOCK_SSH_LOG, JSON.stringify({
  program, argv, config, content, stage, uploads, stdin, agent: process.env.SSH_AUTH_SOCK,
  configMode: statSync(config).mode & 0o777, dirMode: statSync(process.cwd()).mode & 0o777,
}) + '\\n');
if (process.env.MOCK_LAN_DOWN === '1' && content.includes('HostName ${lanIp}\\n')) process.exit(255);
if (stage === 'lock') {
  if (process.env.MOCK_LOCK_BUSY === '1') {
    console.error('Cannot acquire checkout lock');
    process.exit(1);
  }
  console.log('LAN_VERIFY_LOCKED');
  process.exit(0);
}
if (stage === 'upload') {
  if (process.env.MOCK_UPLOAD_FAILURE === '1') {
    console.error('upload diagnostic ${user} ${hostname} ${lanIp} ' + process.cwd());
    process.exit(255);
  }
  process.exit(0);
}
if (stage === 'cleanup') process.exit(process.env.MOCK_CLEANUP_FAILURE === '1' ? 255 : 0);
if (process.env.MOCK_EXEC_DISCONNECT === '1') process.exit(255);
console.log('LAN_VERIFY_STARTED');
if (process.env.MOCK_SSH_FAILURE === '1') {
  console.log('test fs::validates ... FAILED\\ntest result: FAILED. 2 passed; 1 failed; 0 ignored');
  console.error('diagnostic ${user} ${hostname} ${lanIp}');
  process.exitCode = 37;
} else {
  console.log('test result: ok. 2 passed; 0 failed; 0 ignored');
}
`);
  const run = (os, extra) => runCliAsync(['--os', os, '--checkout-dir', checkout, '--atlas-dir', atlas], repo, {
    ...process.env, ...extra, TMPDIR: directory, XDG_RUNTIME_DIR: runtime, SSH_AUTH_SOCK: repo,
    PATH: `${bin}${delimiter}${process.env.PATH}`, MOCK_SSH_RUNTIME: process.execPath,
    MOCK_SSH_SCRIPT: script, MOCK_SSH_LOG: log,
  });
  const attemptsFromLog = () => readFileSync(log, 'utf8').trim().split('\n').map((line) => JSON.parse(line));
  const checkConnection = (attempt, host) => {
    assert.equal(attempt.agent, socket);
    assert.equal(attempt.content, [
      'Host lan-target', `  HostName ${host}`, `  User ${user}`,
      ...(host === hostname ? ['  Port 2222'] : []), '  BatchMode yes', '  StrictHostKeyChecking yes',
      '  ConnectTimeout 12', '  IdentitiesOnly no', '',
    ].join('\n'));
    for (const literal of [user, hostname, lanIp, directory, dirname(attempt.config)]) {
      assert.ok(attempt.argv.every((arg) => !arg.includes(literal)));
    }
    assert.equal(attempt.configMode, 0o600);
    assert.equal(attempt.dirMode, 0o700);
    assert.ok(!existsSync(attempt.config));
    assert.ok(!existsSync(dirname(attempt.config)));
    const configArg = attempt.argv[attempt.argv.indexOf('-F') + 1];
    assert.match(configArg, /^[\w.-]+\.conf$/);
    return ['-F', configArg, '-o', 'BatchMode=yes', '-o', 'StrictHostKeyChecking=yes',
      '-o', 'ConnectTimeout=12', '--', 'lan-target'];
  };
  for (const status of [0, 1]) {
    writeFileSync(log, '');
    const result = await run('macos', { MOCK_SSH_FAILURE: String(status), MOCK_LAN_DOWN: '1' });
    assert.equal(result.status, status, result.stderr);
    assert.ok(result.stdout.includes(sha));
    if (status === 1) {
      assert.match(result.stdout, /macos\/0 +std +37 +2 +1 +0/);
      assert.match(result.stdout, /fs::validates/);
      assert.match(result.stderr, /diagnostic \[redacted\] \[redacted\] \[redacted\]/);
    }
    const attempts = attemptsFromLog();
    assert.equal(attempts.length, 2);
    for (const [index, attempt] of attempts.entries()) {
      assert.deepEqual(attempt.argv.slice(0, -1), [
        '-T', ...checkConnection(attempt, index === 0 ? lanIp : hostname),
      ]);
      assert.equal(attempt.program, 'ssh');
      assert.match(Buffer.from(attempt.stdin, 'base64').toString('utf8'), /^# v[23] git bundle/);
    }
  }
  const [windowsLane] = planTargets(parseOptions(['--os=windows']));
  const payload = remotePayload(checkout, sha, windowsLane);
  for (const { extra, stages, error } of [
    { extra: { MOCK_LAN_DOWN: '1' }, stages: ['lock', 'lock', 'upload', 'run'] },
    { extra: {}, stages: ['lock', 'upload', 'run'] },
    { extra: { MOCK_LOCK_BUSY: '1' }, stages: ['lock'], error: /Cannot acquire checkout lock/ },
    {
      extra: { MOCK_UPLOAD_FAILURE: '1' }, stages: ['lock', 'upload', 'cleanup'],
      error: /Windows SFTP upload did not finish/,
    },
    {
      extra: { MOCK_UPLOAD_FAILURE: '1', MOCK_CLEANUP_FAILURE: '1' },
      stages: ['lock', 'upload', 'cleanup'], error: /Windows SFTP upload did not finish/,
    },
    {
      extra: { MOCK_EXEC_DISCONNECT: '1' }, stages: ['lock', 'upload', 'run'],
      error: /Remote wrapper did not start/,
    },
  ]) {
    writeFileSync(log, '');
    const result = await run('windows', extra);
    assert.equal(result.status, error ? 1 : 0, result.stderr);
    if (error) assert.match(result.stderr, error);
    const attempts = attemptsFromLog();
    assert.deepEqual(attempts.map(({ stage }) => stage), stages);
    const activeConfig = attempts.at(-1).config;
    for (const [index, attempt] of attempts.entries()) {
      const fallback = extra.MOCK_LAN_DOWN && index > 0;
      const target = checkConnection(attempt, fallback ? hostname : lanIp);
      assert.equal(attempt.config === activeConfig, !extra.MOCK_LAN_DOWN || index > 0);
      assert.equal(attempt.stdin, 'ignored');
      if (attempt.stage === 'upload') {
        assert.equal(attempt.program, 'sftp');
        assert.match(attempt.argv[1], /^[\w.-]+\.sftp$/);
        assert.deepEqual(attempt.argv, ['-b', attempt.argv[1], ...target]);
        const [bundle, runner] = attempt.uploads;
        assert.equal(attempt.uploads.length, 2);
        assert.equal(bundle.remote, `${checkout}.lock/head.bundle`);
        assert.match(Buffer.from(bundle.data, 'base64').toString('utf8'), new RegExp(`${sha} HEAD`));
        assert.equal(runner.remote, `${checkout}.lock/runner.ps1`);
        assert.equal(Buffer.from(runner.data, 'base64').toString('utf8'), payload.script);
      } else {
        const command = { lock: payload.lockCommand, run: payload.command, cleanup: payload.cleanupCommand };
        assert.equal(attempt.program, 'ssh');
        assert.deepEqual(attempt.argv, ['-n', '-T', ...target, command[attempt.stage]]);
      }
    }
    if (extra.MOCK_UPLOAD_FAILURE) {
      assert.match(result.stderr, /upload diagnostic (?:\[redacted\] ){3}\[redacted\]/);
    }
    if (extra.MOCK_CLEANUP_FAILURE) {
      assert.match(result.stderr, /lock cleanup could not be confirmed; verify the slot is idle before removing a stale lock/);
    } else {
      assert.doesNotMatch(result.stderr, /lock cleanup could not be confirmed/);
    }
  }
  for (const malformed of [`${user}@${hostname}\n`, `${user} name@${hostname}`, `${user}@${hostname}%`, `${user}@${hostname}:0`]) {
    writeFileSync(log, '');
    const result = await run('macos', { MOCK_SSH_TARGET: malformed });
    assert.equal(result.status, 1);
    assert.match(result.stderr, /Invalid SSH target in Atlas/);
    assert.equal(readFileSync(log, 'utf8'), '');
  }
});
