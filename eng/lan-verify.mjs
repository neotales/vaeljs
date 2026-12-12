#!/usr/bin/env node
import { spawn, spawnSync } from 'node:child_process';
import { createReadStream, statSync } from 'node:fs';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { isIP } from 'node:net';
import { constants, homedir, hostname, tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { pipeline } from 'node:stream/promises';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { parseArgs, stripVTControlCharacters } from 'node:util';

const rust = 'rust@1.100.0';
const ready = 'LAN_VERIFY_STARTED';
const locked = 'LAN_VERIFY_LOCKED';
const revisionPattern = /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/;
const checkoutPattern = /^[a-zA-Z0-9][a-zA-Z0-9_-]{0,62}$/;
const std = [['cargo', 'test', '--locked', '-p', 'vaeljs-std', '--all-features',
  '--test', 'fs_parity', '--test', 'fs', '--test', 'fs_acl']];
const lite = [
  ['cargo', 'test', '--locked', '-p', 'vaeljs-lite-core', '--test', 'fs_parity', '--test', 'dts_drift'],
  ['cargo', 'build', '--locked', '-p', 'vaeljs-lite', '--bin', 'vjs-lite'],
  ['@lite', 'test', 'tests/js/shared/fs.test.js'],
];
const suites = {
  std,
  lite,
  v8: [['cargo', 'test', '--locked', '-p', 'vaeljs-core', '--test', 'core_suite', '--', 'fs::']],
  fs: [...std, ...lite.slice(0, -1), [...lite.at(-1),
    'tests/js/shared/fs_acl.test.js', 'tests/js/shared/node_compat_fs_callbacks.test.js']],
  smoke: [['cargo', 'check', '--locked', '-p', 'vaeljs-std', '--no-default-features', '--features', 'fs', '--tests']],
};

const usage = `Usage: node eng/lan-verify.mjs [options]
  --os <all|windows|macos>        default: all
  --slot <0|1|both>                default: 0; both splits std+lite and v8
  --suite <std|lite|v8|fs|smoke>   default: std; applies to a single slot
  --cmd <custom command>          trusted remote Bash or PowerShell, replaces each selected suite
  --atlas-dir <path>               default: $NEOTALES_WORK_DIR/atlas or Atlas beside the worktree/main checkout
  --checkout-dir <name>            default: vaeljs-lan-verify (relative to the remote home)
  --allow-dirty                    send committed HEAD only even with local edits
  --dry-run                        print the plan without loading Atlas or connecting`;

class CliError extends Error {}

export function parseOptions(args) {
  let values;
  try {
    ({ values } = parseArgs({
      args,
      options: {
        os: { type: 'string', default: 'all' },
        slot: { type: 'string', default: '0' },
        suite: { type: 'string' },
        cmd: { type: 'string' },
        'atlas-dir': { type: 'string' },
        'checkout-dir': { type: 'string', default: 'vaeljs-lan-verify' },
        'dry-run': { type: 'boolean' },
        'allow-dirty': { type: 'boolean' },
        help: { type: 'boolean' },
      },
    }));
  } catch {
    throw new CliError('Unknown option, unexpected argument, or missing option value. See --help.');
  }
  if (!['all', 'windows', 'macos'].includes(values.os)) throw new CliError('Invalid --os. See --help.');
  if (!['0', '1', 'both'].includes(values.slot)) throw new CliError('Invalid --slot. See --help.');
  const suiteExplicit = values.suite !== undefined;
  if (values.slot === 'both' && suiteExplicit) {
    throw new CliError('--slot both fixes the suites to std+lite and v8; omit --suite.');
  }
  values.suite ??= 'std';
  if (!Object.hasOwn(suites, values.suite)) throw new CliError('Invalid --suite. See --help.');
  if (!checkoutPattern.test(values['checkout-dir']) ||
      /^(?:con|prn|aux|nul|com[0-9]|lpt[0-9])$/i.test(values['checkout-dir'])) {
    throw new CliError('Invalid --checkout-dir: use a portable directory name (letters, digits, -, _).');
  }
  if (values.cmd !== undefined && (!values.cmd.trim() || values.cmd.includes('\0') ||
      Buffer.byteLength(values.cmd) > 8192)) {
    throw new CliError('--cmd must be nonempty, contain no NUL, and fit in 8192 UTF-8 bytes.');
  }
  if (values['atlas-dir'] === '') throw new CliError('--atlas-dir must be nonempty.');
  return values;
}

export function planTargets(options) {
  const operatingSystems = options.os === 'all' ? ['windows', 'macos'] : [options.os];
  const lanes = options.slot === 'both'
    ? [[0, ['std', 'lite']], [1, ['v8']]]
    : [[Number(options.slot), [options.suite]]];
  return operatingSystems.flatMap((os) => lanes.map(([slot, names]) => ({
    os, slot, label: `${os}/${slot}`, suite: options.cmd ? 'custom' : names.join('+'),
    commands: options.cmd ? [] : names.flatMap((name) => suites[name]).map((command) => command.map((arg) =>
      arg === '@lite' ? `./target/debug/vjs-lite${os === 'windows' ? '.exe' : ''}` : arg)),
    custom: options.cmd,
  })));
}

function terminalText(text) {
  return stripVTControlCharacters(text).replace(/[\p{Cc}\p{Cf}]/gu, (char) =>
    ['\n', '\t'].includes(char) ? char : '');
}

const fileExtensions = new Set([
  'rs', 'js', 'mjs', 'cjs', 'ts', 'mts', 'cts', 'jsx', 'tsx', 'json', 'jsonc', 'toml', 'yml', 'yaml',
  'md', 'sh', 'ps1', 'cmd', 'bat', 'exe', 'lib', 'dll', 'so', 'dylib', 'txt', 'lock', 'vts', 'vjs',
  'py', 'c', 'h', 'cpp',
]);

export function sanitizeOutput(text, secrets = []) {
  // Match configured home paths in either slash convention. Escape every literal before
  // joining the alternatives; none of the supplied identifiers can inject regex syntax.
  const literals = [...new Set(secrets.filter(Boolean).flatMap((secret) =>
    [secret, secret.replaceAll('\\', '/'), secret.replaceAll('/', '\\')]))];
  const escaped = literals.sort((a, b) => b.length - a.length)
    .map((value) => value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'));
  const cleaned = terminalText(text);
  const known = escaped.length ? cleaned.replace(new RegExp(escaped.join('|'), 'gi'), '[redacted]') : cleaned;
  return known
    .replace(/(?:\b[A-Z]:)?[\\/](?:Users|home)[\\/][^\\/\s"'<>]+/gi, '[home]')
    .replace(/(?:[A-Za-z0-9_.+\\-]+|\[redacted\])@(?:\[redacted\]|\[[A-Za-z0-9:.%_-]+\]|[A-Za-z0-9_.:%-]+)/g,
      '[address]')
    .replace(/[A-Za-z0-9_.:%-]+/g, (token) => {
      // First handle whole IPv6 tokens (including scope IDs), then handle
      // IPv4 and DNS labels between delimiters such as a trailing colon.
      const value = token.endsWith('.') ? token.slice(0, -1) : token;
      if (isIP(value.split('%', 1)[0])) return '[address]';
      return token.split(':').map((part) => {
        const name = part.endsWith('.') ? part.slice(0, -1) : part;
        return /^\d{1,3}(?:\.\d{1,3}){3}$/.test(name) ||
          (/^(?:[A-Za-z0-9_-]+\.)+[A-Za-z][A-Za-z0-9-]*$/.test(name) &&
            !fileExtensions.has(name.slice(name.lastIndexOf('.') + 1).toLowerCase()))
          ? '[address]' : part;
      }).join(':');
    });
}

export function findAgent(env = process.env) {
  const runtime = env.XDG_RUNTIME_DIR;
  const candidates = [env.SSH_AUTH_SOCK, ...(runtime ? [
    join(runtime, 'gcr', 'ssh'), join(runtime, 'ssh-agent.socket'), join(runtime, 'keyring', 'ssh'),
  ] : [])];
  return candidates.find((path) => {
    if (!path) return false;
    try {
      return statSync(path).isSocket();
    } catch {
      return false;
    }
  });
}

function git(cwd, ...args) {
  const result = spawnSync('git', args, {
    cwd, encoding: 'utf8', env: { ...process.env, GIT_OPTIONAL_LOCKS: '0' },
    stdio: ['ignore', 'pipe', 'ignore'],
  });
  if (result.status !== 0) throw new CliError('Local Git command failed. Check the worktree and Git installation.');
  return result.stdout.trim();
}

export function inspectWorktree(cwd, allowDirty) {
  const root = git(cwd, 'rev-parse', '--show-toplevel');
  if (git(root, 'status', '--porcelain=v1', '--untracked-files=all') && !allowDirty) {
    throw new CliError('Local worktree is dirty. Commit your changes or use --allow-dirty (HEAD only).');
  }
  const revision = git(root, 'rev-parse', '--verify', 'HEAD');
  if (!revisionPattern.test(revision)) throw new CliError('Could not resolve an immutable Git revision.');
  return { root, revision };
}

export function resolveAtlasDir(cwd, repoRoot, explicit, workDir) {
  if (explicit !== undefined) return resolve(cwd, explicit);
  if (workDir) return resolve(cwd, workDir, 'atlas');

  const sibling = resolve(repoRoot, '..', 'atlas');
  if (statSync(join(sibling, 'eng', 'vars', 'index.ts'), { throwIfNoEntry: false })?.isFile()) return sibling;
  const common = resolve(repoRoot, git(repoRoot, 'rev-parse', '--git-common-dir'));
  return basename(common) === '.git' ? resolve(dirname(common), '..', 'atlas') : sibling;
}

export function packHead(root, revision, bundle) {
  git(root, 'bundle', 'create', bundle, 'HEAD');
  if (git(root, 'bundle', 'list-heads', bundle) !== `${revision} HEAD`) {
    throw new CliError('Local HEAD changed while packing the bundle. Run verification again.');
  }
}

const quoteBash = (value) => `'${value.replaceAll("'", "'\\''")}'`;
const quotePowerShell = (value) => `'${value.replaceAll("'", "''")}'`;
const utf8Base64 = (value) => Buffer.from(value, 'utf8').toString('base64');
const psBase64 = (value) => Buffer.from(value, 'utf16le').toString('base64');

function validateScriptInputs(name, revision) {
  if (!checkoutPattern.test(name) || !revisionPattern.test(revision)) {
    throw new CliError('Cannot construct a remote script for an invalid checkout or revision.');
  }
}

export function macScript(name, revision, lane) {
  validateScriptInputs(name, revision);
  const commands = lane.custom === undefined
    ? lane.commands.map((args) => `run ${args.map(quoteBash).join(' ')}`).join('\n')
    : `custom=$(printf '%s' '${utf8Base64(lane.custom)}' | base64 -D && printf '.')\nrun bash -c "\${custom%.}"`;
  return `set -eu
printf '%s\\n' '${ready}'
umask 077
cd "$HOME"
checkout="$HOME/${name}"
lock="$checkout.lock"
if ! mkdir "$lock"; then
  printf '%s\\n' 'Cannot acquire checkout lock; ensure the slot is idle before removing a stale lock.' >&2
  exit 1
fi
trap 'rm -f "$lock/head.bundle"; rmdir "$lock"' EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
cat > "$lock/head.bundle"
if [ ! -e "$checkout" ] && [ ! -L "$checkout" ]; then
  mkdir "$checkout"
  git init --quiet "$checkout"
  git -C "$checkout" config --local lan-verify.managed true
fi
if [ -L "$checkout" ] || [ -L "$checkout/.git" ] || [ ! -d "$checkout/.git" ]; then
  printf '%s\\n' 'Remote checkout is not a dedicated Git directory.' >&2
  exit 1
fi
cd "$checkout"
if [ "$(git config --local --get lan-verify.managed || true)" != true ]; then
  printf '%s\\n' 'Remote checkout is not managed by LAN verification; choose a fresh --checkout-dir.' >&2
  exit 1
fi
status=$(git status --porcelain=v1 --untracked-files=all)
if [ -n "$status" ]; then
  printf '%s\\n' 'Remote checkout is dirty; refusing to replace it.' >&2
  exit 1
fi
git fetch --quiet --no-tags "$lock/head.bundle" HEAD
if [ "$(git rev-parse --verify FETCH_HEAD)" != '${revision}' ]; then
  printf '%s\\n' 'Bundle revision mismatch.' >&2
  exit 1
fi
git checkout --quiet -f --detach FETCH_HEAD
if [ "$(git rev-parse --verify HEAD)" != '${revision}' ]; then
  printf '%s\\n' 'Remote HEAD mismatch.' >&2
  exit 1
fi
rm -f "$lock/head.bundle"
export CARGO_TARGET_DIR="$PWD/target"
export TMPDIR="$CARGO_TARGET_DIR/lan-tmp"
mkdir -p "$TMPDIR"
mise=mise
if [ -x /usr/local/bin/mise ]; then mise=/usr/local/bin/mise; fi
if ! command -v "$mise" >/dev/null 2>&1; then
  printf '%s\\n' 'Install mise and provision the pinned Rust toolchain on this runner.' >&2
  exit 1
fi
run() { "$mise" exec '${rust}' -- "$@"; }
run rustc -vV
run cargo -V
${commands}
`;
}

const findVcvars = String.raw`
  $roots = @($env:ProgramFiles, [Environment]::GetEnvironmentVariable('ProgramFiles(x86)')) |
    Where-Object { $_ } | Select-Object -Unique
  $vcvars = $null
  foreach ($root in $roots) {
    $vswhere = Join-Path $root 'Microsoft Visual Studio\Installer\vswhere.exe'
    if (Test-Path -LiteralPath $vswhere -PathType Leaf) {
      $installs = & $vswhere -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
      foreach ($install in $installs) {
        if (!$install) { continue }
        $candidate = Join-Path $install 'VC\Auxiliary\Build\vcvars64.bat'
        if (Test-Path -LiteralPath $candidate -PathType Leaf) { $vcvars = $candidate; break }
      }
    }
    if ($vcvars) { break }
    foreach ($year in '2022', '2019') {
      foreach ($edition in 'BuildTools', 'Enterprise', 'Professional', 'Community') {
        $candidate = Join-Path $root "Microsoft Visual Studio\$year\$edition\VC\Auxiliary\Build\vcvars64.bat"
        if (Test-Path -LiteralPath $candidate -PathType Leaf) { $vcvars = $candidate; break }
      }
      if ($vcvars) { break }
    }
    if ($vcvars) { break }
  }
  if (!$vcvars) {
    throw 'MSVC vcvars64.bat not found. Install Visual Studio Build Tools with the Desktop development with C++ workload.'
  }
`;

export function windowsScript(name, revision, lane) {
  validateScriptInputs(name, revision);
  const hasCustom = lane.custom !== undefined;
  const commands = hasCustom
    ? [['powershell.exe', '-NoProfile', '-NonInteractive', '-File', `..\\${name}.lock\\custom.ps1`]]
    : lane.commands;
  // Capture $? before the epilogue runs any commands. A cmdlet may fail without a native exit code.
  const saveCustom = hasCustom
    ? `\n  [IO.File]::WriteAllBytes((Join-Path $lock 'custom.ps1'), [Convert]::FromBase64String('${utf8Base64(`\uFEFF${lane.custom}
$lanVerifySucceeded = $?
if ($LASTEXITCODE -is [int] -and $LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
if (-not $lanVerifySucceeded) { exit 1 }
exit 0
`)}'))`
    : '';
  const suiteScript = `
$ErrorActionPreference = 'Stop'
if (!(Get-Command mise -CommandType Application -ErrorAction SilentlyContinue)) {
  throw 'Install mise and provision the pinned Rust toolchain on this runner.'
}
function Run-Mise {
  & mise exec '${rust}' -- @args
  if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}
${[['rustc', '-vV'], ['cargo', '-V'], ...commands]
    .map((args) => `Run-Mise ${args.map(quotePowerShell).join(' ')}`).join('\n')}
`;
  const batch = [
    '@echo off',
    'call "%LAN_VCVARS%" >nul',
    'if errorlevel 1 exit /b %ERRORLEVEL%',
    `powershell.exe -NoProfile -NonInteractive -File ..\\${name}.lock\\suite.ps1`,
    'exit /b %ERRORLEVEL%',
  ].join('\r\n');
  return String.raw`$ErrorActionPreference = 'Stop'
$checkout = Join-Path $HOME '${name}'
$lock = "$checkout.lock"
function Run-Git {
  & git @args
  if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}
try {
  [Console]::WriteLine('${ready}')
  $bundle = Join-Path $lock 'head.bundle'
  if (!(Test-Path -LiteralPath $bundle -PathType Leaf)) { throw 'Uploaded bundle is missing.' }
  if (!(Test-Path -LiteralPath $checkout)) {
    New-Item -ItemType Directory -Path $checkout | Out-Null
    Run-Git init --quiet $checkout
    Run-Git -C $checkout config --local lan-verify.managed true
  }
  $gitDir = Join-Path $checkout '.git'
  foreach ($dir in $checkout, $gitDir) {
    $item = Get-Item -Force -LiteralPath $dir -ErrorAction SilentlyContinue
    if (!$item -or !$item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
      throw 'Remote checkout is not a dedicated Git directory.'
    }
  }
  Set-Location -LiteralPath $checkout
  if ((& git config --local --get lan-verify.managed) -cne 'true') {
    throw 'Remote checkout is not managed by LAN verification; choose a fresh --checkout-dir.'
  }
  if (Run-Git status --porcelain=v1 --untracked-files=all) {
    throw 'Remote checkout is dirty; refusing to replace it.'
  }
  Run-Git fetch --quiet --no-tags $bundle HEAD
  if ((Run-Git rev-parse --verify FETCH_HEAD) -cne '${revision}') { throw 'Bundle revision mismatch.' }
  Run-Git checkout --quiet -f --detach FETCH_HEAD
  if ((Run-Git rev-parse --verify HEAD) -cne '${revision}') { throw 'Remote HEAD mismatch.' }
  Remove-Item -LiteralPath $bundle
  $env:CARGO_TARGET_DIR = Join-Path $checkout 'target'
  ${findVcvars}
  $env:LAN_VCVARS = $vcvars
  [IO.File]::WriteAllBytes((Join-Path $lock 'run.cmd'), [Convert]::FromBase64String('${utf8Base64(batch)}'))
  [IO.File]::WriteAllBytes((Join-Path $lock 'suite.ps1'), [Convert]::FromBase64String('${utf8Base64('\uFEFF' + suiteScript)}'))${saveCustom}
  & cmd.exe /d /v:off /c ${quotePowerShell(`..\\${name}.lock\\run.cmd`)}
  exit $LASTEXITCODE
} finally {
  Set-Location -LiteralPath $HOME
  Remove-Item -LiteralPath $lock -Recurse -Force -ErrorAction Continue
}
`;
}

export function remotePayload(name, revision, lane) {
  if (lane.os === 'macos') return { command: `bash -c ${quoteBash(macScript(name, revision, lane))}` };
  const script = windowsScript(name, revision, lane);
  const lockDirectory = `${name}.lock`;
  const powershell = 'powershell.exe -NoProfile -NonInteractive -InputFormat None';
  const lockPath = `Join-Path $HOME '${lockDirectory}'`;
  const acquire = `
$ErrorActionPreference = 'Stop'
$lock = ${lockPath}
try {
  New-Item -ItemType Directory -Path $lock | Out-Null
  # New-Item checks existence separately from directory creation. Claim the
  # lock atomically even if two contenders both get past that check.
  [IO.File]::Open((Join-Path $lock 'owner'), 'CreateNew').Dispose()
} catch {
  throw 'Cannot acquire checkout lock; ensure the slot is idle before removing a stale lock.'
}
[Console]::WriteLine('${locked}')
`;
  const cleanup = `Remove-Item -LiteralPath (${lockPath}) -Recurse -Force -ErrorAction Stop`;
  return {
    command: `${powershell} -ExecutionPolicy Bypass -File ${lockDirectory}\\runner.ps1`,
    lockCommand: `${powershell} -EncodedCommand ${psBase64(acquire)}`,
    cleanupCommand: `${powershell} -EncodedCommand ${psBase64(cleanup)}`,
    lockDirectory, script,
  };
}

export function summarizeOutput(lines) {
  const counts = { reports: 0, passed: 0, failed: 0, skipped: 0, failures: [] };
  for (const line of lines) countLine(counts, line);
  return counts;
}

function countLine(counts, line) {
  const cargo = /^test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored/.exec(line);
  const js = /^# \d+ selected file\(s\): \d+ test\(s\): (\d+) passed, (\d+) failed, (\d+) pending, (\d+) unhandled, (\d+) unsettled; (\d+) file\(s\) failed/.exec(line);
  if (cargo || js) {
    const [, passed, failed, ignoredOrPending] = cargo ?? js;
    counts.reports++;
    counts.passed += Number(passed);
    counts.failed += Number(failed);
    counts.skipped += cargo ? Number(ignoredOrPending) : 0;
    if (js) {
      counts.pending = (counts.pending ?? 0) + Number(js[3]);
      counts.unhandled = (counts.unhandled ?? 0) + Number(js[4]);
      counts.unsettled = (counts.unsettled ?? 0) + Number(js[5]);
      counts.filesFailed = (counts.filesFailed ?? 0) + Number(js[6]);
    }
  }
  const failure = /^test (.+) \.\.\. FAILED$/.exec(line) ?? /^not ok \d+ - (.+)$/.exec(line);
  if (failure) counts.failures.push(failure[1]);
}

function resolveTarget(inventory, lane) {
  const primary = inventory.hosts[lane.os === 'windows' ? 'windowsTest' : 'macosTest'];
  const runners = inventory.hosts.testRunners[lane.os];
  const runner = lane.slot === 0
    ? primary
    : runners.find((entry) => entry.hostname !== primary.hostname);
  if (!runner?.sshTarget || (runner.arch && runner.arch !== 'x86_64')) {
    throw new CliError('Native x86_64 runner slot is not configured in Atlas.');
  }
  const lan = inventory.lanSshTarget(runner);
  const routes = [...new Set([lan, runner.sshTarget].filter(Boolean))].map(parseSshRoute);
  return {
    routes,
    secrets: [runner.hostname, runner.user, runner.lanIp, runner.sshTarget, lan,
      runner.hostname?.split('.')[0], ...routes.flatMap(({ user, host }) =>
        [user, host, isIP(host) ? null : host.split('.')[0]])],
  };
}

function parseSshRoute(route) {
  // Permit DNS names, plain IPs and host:port (bracket IPv6 when specifying a port).
  // Check the full match: JavaScript's $ can match before a final newline.
  const address = typeof route === 'string' &&
    /^([A-Za-z0-9_][A-Za-z0-9_.-]*)@([A-Za-z0-9_.:[\]-]+)$/.exec(route);
  if (address && address[0] === route) {
    const [, user, destination] = address;
    if (isIP(destination) === 6) return { user, host: destination };
    const ipv6 = /^\[([a-f0-9:.]+)\](?::([0-9]+))?$/i.exec(destination);
    const dns = /^([A-Za-z0-9_](?:[A-Za-z0-9_-]*[A-Za-z0-9_])?(?:\.[A-Za-z0-9_](?:[A-Za-z0-9_-]*[A-Za-z0-9_])?)*\.?)(?::([0-9]+))?$/.exec(destination);
    const match = ipv6 && isIP(ipv6[1]) === 6 ? ipv6 : dns;
    if (match) {
      const [, host, port] = match;
      if (port === undefined || (Number(port) >= 1 && Number(port) <= 65535)) {
        return { user, host, port: port === undefined ? undefined : Number(port) };
      }
    }
  }
  throw new CliError('Invalid SSH target in Atlas.');
}

async function writeSshConfig({ user, host, port }, directory, config) {
  await writeFile(join(directory, config), [
    'Host lan-target',
    `  HostName ${host}`,
    `  User ${user}`,
    ...(port === undefined ? [] : [`  Port ${port}`]),
    '  BatchMode yes',
    '  StrictHostKeyChecking yes',
    '  ConnectTimeout 12',
    '  IdentitiesOnly no',
    '',
  ].join('\n'), { mode: 0o600, flag: 'wx' });
}

async function runTransport(program, args, connection, { input, marker = ready } = {}) {
  const child = spawn(program, args, {
    ...connection, stdio: [input ? 'pipe' : 'ignore', 'pipe', 'pipe'],
  });
  const completed = new Promise((resolveResult) => {
    child.once('error', () => resolveResult({ code: null, signal: null }));
    child.once('close', (code, signal) => resolveResult({ code, signal }));
  });
  const counts = summarizeOutput([]);
  const tail = [];
  let started = false;
  for (const output of [child.stdout, child.stderr]) {
    const lines = createInterface({ input: output, crlfDelay: Infinity });
    lines.on('line', (raw) => {
      const line = raw.length > 8192 ? '[oversized output line omitted]' : terminalText(raw);
      if (output === child.stdout && line === marker) {
        started = true;
      } else {
        countLine(counts, line);
        if (tail.length === 12) tail.shift();
        tail.push(line);
      }
    });
    lines.on('error', () => child.kill());
  }
  const transferred = input ? pipeline(createReadStream(input), child.stdin).then(() => true, () => false) : true;
  const [{ code, signal }, sent] = await Promise.all([completed, transferred]);
  return { code, signal, sent, started, counts, tail };
}

async function runAttempt(lane, route, payload, bundle, agent, config) {
  const cwd = dirname(bundle);
  await writeSshConfig(route, cwd, config);
  const connection = { cwd, env: { ...process.env, SSH_AUTH_SOCK: agent } };
  // Relative config and batch paths keep the local temp directory out of argv.
  const target = ['-F', config, '-o', 'BatchMode=yes', '-o', 'StrictHostKeyChecking=yes',
    '-o', 'ConnectTimeout=12', '--', 'lan-target'];
  if (lane.os === 'macos') {
    const result = await runTransport('ssh', ['-T', ...target, payload.command], connection, { input: bundle });
    return { ...result, retryable: result.code === 255 && !result.started };
  }

  // Windows OpenSSH can fail to deliver stdin EOF to PowerShell. Use SFTP for
  // both files, and never attach an input pipe to any of the Windows commands.
  const ssh = (command, options) => runTransport('ssh', ['-n', '-T', ...target, command], connection, options);
  const runner = `${config}.ps1`;
  const batch = `${config}.sftp`;
  await writeFile(join(cwd, runner), payload.script, { mode: 0o600, flag: 'wx' });
  await writeFile(join(cwd, batch), [
    `put ${basename(bundle)} ${payload.lockDirectory}/head.bundle`,
    `put ${runner} ${payload.lockDirectory}/runner.ps1`,
    '',
  ].join('\n'), { mode: 0o600, flag: 'wx' });

  const acquired = await ssh(payload.lockCommand, { marker: locked });
  if (!acquired.started) {
    return { ...acquired, retryable: acquired.code === 255, failReason: 'Windows checkout lock was not acquired.' };
  }
  let handedOff = false;
  let outcome;
  try {
    if (acquired.code !== 0) return outcome = { ...acquired, failReason: 'Windows checkout lock did not finish acquiring.' };
    const uploaded = await runTransport('sftp', ['-b', batch, ...target], connection);
    if (uploaded.code !== 0) return outcome = { ...uploaded, failReason: 'Windows SFTP upload did not finish.' };
    // Once dispatched, the runner owns cleanup. A lost connection does not
    // prove it stopped, so do not remove its lock or try another route.
    handedOff = true;
    return await ssh(payload.command);
  } catch (error) {
    if (handedOff) throw error;
    return outcome = { code: null, signal: null, sent: false, started: false, counts: summarizeOutput([]), tail: [],
      failReason: error instanceof CliError ? error.message : 'Native runner failed to start.' };
  } finally {
    if (!handedOff) {
      const cleanup = await ssh(payload.cleanupCommand).catch(() => null);
      if (cleanup?.code !== 0 && outcome) {
        outcome.failReason += ' Warning: lock cleanup could not be confirmed; verify the slot is idle before removing a stale lock.';
      }
    }
  }
}

async function runLane(lane, worktree, options, inventory, bundle, agent) {
  const start = performance.now();
  let secrets = [];
  try {
    const target = resolveTarget(inventory, lane);
    secrets = [...target.secrets, dirname(bundle)];
    const payload = remotePayload(options['checkout-dir'], worktree.revision, lane);
    let outcome;
    for (const [index, route] of target.routes.entries()) {
      const config = `ssh-${lane.os}-${lane.slot}-${index}.conf`;
      outcome = await runAttempt(lane, route, payload, bundle, agent, config);
      // Only fall back for a transport failure before the remote wrapper or lock starts.
      if (!outcome.retryable) break;
    }
    const { counts, code, signal, sent, started, tail } = outcome;
    const requireTests = lane.suite !== 'smoke' && lane.suite !== 'custom';
    const failReason = outcome.failReason ?? (!started ? 'Remote wrapper did not start; check SSH access and the remote shell.'
      : !sent ? 'Bundle transfer did not finish.'
        : requireTests && !counts.passed && !counts.failed ? 'No executed tests reported.' : '');
    const exit = code ?? (signal ? `signal ${signal} (${128 + constants.signals[signal]})` : 'not started');
    return { ...lane, ok: code === 0 && !failReason, exit, counts, failReason, tail, secrets,
      seconds: ((performance.now() - start) / 1000).toFixed(1) };
  } catch (error) {
    return { ...lane, ok: false, exit: 'not started', counts: summarizeOutput([]), secrets,
      failReason: error instanceof CliError ? error.message : 'Native runner failed to start.',
      tail: [], seconds: ((performance.now() - start) / 1000).toFixed(1) };
  }
}

async function loadInventory(atlasDir) {
  try {
    const vars = await import(pathToFileURL(join(atlasDir, 'eng', 'vars', 'index.ts')).href);
    return { hosts: vars.requireHosts(), lanSshTarget: vars.lanSshTarget };
  } catch {
    throw new CliError('Cannot load runner inventory. Check --atlas-dir, Atlas access and TypeScript support in Node/Bun.');
  }
}

export async function main(args, { cwd = process.cwd(), inventory = loadInventory } = {}) {
  let directory;
  try {
    const options = parseOptions(args);
    if (options.help) {
      console.log(usage);
      return 0;
    }
    const worktree = inspectWorktree(cwd, options['allow-dirty']);
    const lanes = planTargets(options);
    if (options['dry-run']) {
      console.log(`Dry run for ${worktree.revision} (committed HEAD only; no SSH or Atlas access)`);
      for (const lane of lanes) console.log(`  ${lane.label}  ${lane.suite}`);
      return 0;
    }
    const agent = findAgent();
    if (!agent) throw new CliError('No SSH agent socket found. Start an agent and load the authorized key.');
    const atlasDir = resolveAtlasDir(cwd, worktree.root, options['atlas-dir'], process.env.NEOTALES_WORK_DIR);
    const hostInventory = await inventory(atlasDir);
    directory = await mkdtemp(resolve(tmpdir(), 'vaeljs-lan-'));
    const bundle = join(directory, 'head.bundle');
    packHead(worktree.root, worktree.revision, bundle);
    const results = await Promise.all(lanes.map((lane) =>
      runLane(lane, worktree, options, hostInventory, bundle, resolve(agent))));
    const secrets = [homedir(), process.env.USER, process.env.USERNAME, hostname(), worktree.root,
      ...results.flatMap((result) => result.secrets)];
    console.log(`Native verification of ${worktree.revision}`);
    console.log('Target       Suite      Exit              Passed  Failed  Ignored  Seconds');
    for (const result of results) {
      const { label, suite, exit, counts, seconds } = result;
      const cell = (value, width) => String(counts.reports ? value : '-').padStart(width);
      console.log(`${label.padEnd(13)}${suite.padEnd(11)}${String(exit).padEnd(17)}${cell(counts.passed, 6)}`
        + `${cell(counts.failed, 8)}${cell(counts.skipped, 9)}${seconds.padStart(9)}`);
    }
    for (const { label, counts, ok, failReason, tail } of results) {
      for (const failure of counts.failures) console.log(`  ${label}: ${sanitizeOutput(failure, secrets)}`);
      if (counts.pending || counts.unhandled || counts.unsettled || counts.filesFailed) {
        console.log(`  ${label}: JS pending=${counts.pending}, unhandled=${counts.unhandled}, `
          + `unsettled=${counts.unsettled}, files failed=${counts.filesFailed}`);
      }
      if (!ok) {
        if (failReason) console.error(`  ${label}: ${failReason}`);
        for (const line of tail) console.error(`  ${label}: ${sanitizeOutput(line, secrets)}`);
      }
    }
    return results.every((result) => result.ok) ? 0 : 1;
  } catch (error) {
    console.error(error instanceof CliError ? error.message : 'LAN verification failed during local setup.');
    return 1;
  } finally {
    if (directory) await rm(directory, { recursive: true, force: true }).catch(() => {
      console.error('Could not remove the temporary local bundle directory.');
    });
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exitCode = await main(process.argv.slice(2));
}
