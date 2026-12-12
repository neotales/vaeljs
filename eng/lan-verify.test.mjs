import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import {
  existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync,
} from 'node:fs';
import { createServer } from 'node:net';
import { delimiter, join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import {
  findAgent, macScript, packHead, parseOptions, planTargets, remotePayload,
  sanitizeOutput, summarizeOutput, windowsScript,
} from './lan-verify.mjs';

const root = fileURLToPath(new URL('../', import.meta.url));
const cli = fileURLToPath(new URL('./lan-verify.mjs', import.meta.url));
const revision = 'a'.repeat(40);
const checkout = 'verification-fixture';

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
  assert.equal(payload.prefix.toString('utf8'), ps);
  assert.ok(payload.command.length < 8191);
  const encoded = payload.command.split(' ').at(-1);
  assert.ok(Buffer.from(encoded, 'base64').toString('utf16le').includes(`byte[] ${payload.prefix.length}`));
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

// Opt in on Linux with a local PowerShell executable; cmd and Visual Studio are
// fixtures here, not a substitute for native MSVC verification.
if (process.platform === 'linux' && process.env.LAN_VERIFY_TEST_PWSH) {
  test('Windows bootstrap consumes a real bundle, reports missing MSVC, and propagates cmd exit', (t) => {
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
    const { command, prefix } = remotePayload(checkout, sha, lane);
    const remote = () => invoke(process.env.LAN_VERIFY_TEST_PWSH, command.split(' ').slice(1), {
      env: {
        ...process.env, HOME: home, PATH: `${bin}${delimiter}${process.env.PATH}`, ProgramFiles: programFiles,
      },
      input: Buffer.concat([prefix, readFileSync(bundle)]),
    });
    const lock = join(home, `${checkout}.lock`);
    const missing = remote();
    assert.equal(missing.status, 1);
    assert.match(missing.stderr, /MSVC vcvars64\.bat not found/);
    assert.ok(!existsSync(lock));
    const build = join(programFiles, 'Microsoft Visual Studio', '2022', 'BuildTools', 'VC', 'Auxiliary', 'Build');
    mkdirSync(build, { recursive: true });
    writeFileSync(join(build, 'vcvars64.bat'), '');
    writeFileSync(join(bin, 'cmd.exe'), `#!/bin/sh
set -eu
test -f "$LAN_VCVARS"
test -f "../${checkout}.lock/run.cmd"
test ! -e "../${checkout}.lock/head.bundle"
test "$CARGO_TARGET_DIR" = "$PWD/target"
exit 37
`, { mode: 0o700 });
    const executed = remote();
    assert.equal(executed.status, 37, executed.stderr);
    assert.equal(git(join(home, checkout), 'rev-parse', 'HEAD'), sha);
    assert.ok(!existsSync(lock));
  });
}

test('mock SSH verifies agent discovery, fallback, secure flags and sanitized failure summaries', {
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
  const target = { hostname, user, lanIp, sshTarget: `${user}@${hostname}`, arch: 'x86_64' };
  writeFileSync(join(vars, 'index.ts'), `
export function requireHosts() {
  return ${JSON.stringify({ macosTest: target, testRunners: { macos: [target] } })};
}
export function lanSshTarget(host: {user: string; lanIp: string}) {
  return host.user + '@' + host.lanIp;
}
`);
  writeFileSync(join(bin, 'ssh'), `#!/bin/sh
set -eu
[ "$SSH_AUTH_SOCK" = "$XDG_RUNTIME_DIR/gcr/ssh" ]
[ "$1 $2 $3 $4 $5 $6 $7 $8" = '-T -o BatchMode=yes -o StrictHostKeyChecking=yes -o ConnectTimeout=12 --' ]
test -n "\${10}"
cat >/dev/null
if [ "$9" = '${target.sshTarget}' ]; then exit 255; fi
[ "$9" = '${user}@${lanIp}' ]
printf '%s\\n' 'LAN_VERIFY_STARTED' 'test fs::validates ... FAILED' 'test result: FAILED. 2 passed; 1 failed; 0 ignored'
printf '%s\\n' 'diagnostic ${user} ${hostname} ${lanIp}' >&2
exit 37
`, { mode: 0o700 });
  const result = await runCliAsync(['--os=macos', '--atlas-dir', atlas], repo, {
    ...process.env, TMPDIR: directory, XDG_RUNTIME_DIR: runtime, SSH_AUTH_SOCK: repo,
    PATH: `${bin}${delimiter}${process.env.PATH}`,
  });
  assert.equal(result.status, 1);
  assert.ok(result.stdout.includes(sha));
  assert.match(result.stdout, /macos\/0 +std +37 +2 +1 +0/);
  assert.match(result.stdout, /fs::validates/);
  assert.match(result.stderr, /diagnostic \[redacted\] \[redacted\] \[redacted\]/);
});
