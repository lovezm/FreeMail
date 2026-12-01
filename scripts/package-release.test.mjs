import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFile, mkdtemp, mkdir, readFile, readdir, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { checksums, detectVersion, ensureTag, stage, validateVersion } from './package-release.mjs';

const v = '1.2.3';
async function fixtures(t) {
  const repo = await mkdtemp(path.join(tmpdir(), 'freemail-release-'));
  t.after(() => rm(repo, { recursive: true, force: true }));
  const output = path.join(repo, 'packages');
  const bundle = async (name, data) => {
    const dir = path.join(repo, 'bundle', name.split('/')[0]);
    await mkdir(dir, { recursive: true });
    await writeFile(path.join(repo, 'bundle', name), data);
  };
  return { bundle, output, build: platform => stage(v, platform, path.join(repo, 'bundle'), output) };
}

test('版本取自桌面 Cargo 包，禁止文件路径或输出注入', () => {
  const version = detectVersion();
  assert.equal(validateVersion(version), version);
  assert.equal(validateVersion('0.1.0-beta.2'), '0.1.0-beta.2');
  for (const invalid of ['../1.2.3', 'v1.2.3', '1.2.3\nname=bad', '']) assert.throws(() => validateVersion(invalid));
});

test('仅在手动运行时构建；所有平台通过后才串行发布', async () => {
  const workflow = await readFile(new URL('../.github/workflows/package.yml', import.meta.url), 'utf8');
  // 约束外部行为，避免将来又随分支或标签推送自动打包。
  assert.deepEqual(workflow.match(/^on:\n((?: +[^\n]+\n)+)/m)?.[1].trim(), 'workflow_dispatch:');
  assert.match(workflow, /ref: \$\{\{ github.sha \}\}/);
  assert.equal((workflow.match(/ref: \$\{\{ needs.version.outputs.commit \}\}/g) || []).length, 3);
  assert.match(workflow, /  assemble:\n    needs: \[version, build\]/);
  assert.match(workflow, /  publish:\n    needs: \[version, assemble\]/);
  assert.match(workflow, /group: freemail-release-\$\{\{ needs.version.outputs.version \}\}/);
  assert.match(workflow, /run: bash scripts\/publish-release.sh/);
});

test('两种 Mac 安装包均在 Intel 构建机上构建，并在上传前验证磁盘映像中的应用', async () => {
  const workflow = await readFile(new URL('../.github/workflows/package.yml', import.meta.url), 'utf8');
  for (const [platform, target] of [['macos_arm64', 'aarch64'], ['macos_x64', 'x86_64']]) {
    assert.ok(workflow.includes(`runner: macos-15-intel, platform: ${platform}, target: ${target}-apple-darwin, bundles: dmg`));
  }
  const stage = workflow.indexOf('node scripts/package-release.mjs stage');
  const verify = workflow.indexOf('bash scripts/verify-macos-bundle.sh');
  assert.ok(stage >= 0 && stage < verify && verify < workflow.indexOf('uses: actions/upload-artifact'));
});

test('发布脚本：下载指南直链与上传文件逐一对应，保留更新日志、预发布标记和失败保护', async t => {
  const dir = await mkdtemp(path.join(tmpdir(), 'freemail-publish-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  for (const sub of ['bin', 'scripts', 'packages']) await mkdir(path.join(dir, sub));
  for (const file of ['package-release.mjs', 'publish-release.sh']) {
    await copyFile(new URL(file, import.meta.url), path.join(dir, 'scripts', file));
  }
  const git = (...args) => execFileSync('git', ['-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
    '-c', 'commit.gpgsign=false', ...args], { cwd: dir, encoding: 'utf8' }).trim();
  git('init', '-q', '--initial-branch=main');
  git('init', '-q', '--bare', 'target.git');
  git('remote', 'add', 'origin', './target.git');
  git('commit', '-q', '--allow-empty', '-m', 'version under test');
  const commit = git('rev-parse', 'HEAD');
  // gh 使用替身，git 使用临时本机裸库。完全不依赖远程服务/登录。
  await writeFile(path.join(dir, 'bin', 'gh'), `#!/bin/sh
case "$1 $2" in
  "release view") test "$DUPLICATE" = yes ;;
  "auth setup-git") exit 0 ;;
  "release create") printf '%s\\0' "$@" > published-args ;;
  *) exit 9 ;;
esac
`, { mode: 0o755 });
  const publish = (version, duplicate = 'no') => execFileSync('bash', ['scripts/publish-release.sh'], {
    cwd: dir, stdio: 'pipe', env: { ...process.env, PATH: path.join(dir, 'bin') + path.delimiter + process.env.PATH,
      GH_REPO: 'fixture/no-network', VERSION: version, COMMIT: commit, DUPLICATE: duplicate },
  });
  for (const version of ['1.0.0-beta.1', '1.0.0']) {
    const packages = path.join(dir, 'packages');
    await rm(packages, { recursive: true });
    await mkdir(packages);
    const systems = {
      'linux_x64.deb': /Debian|Ubuntu/i, 'linux_x64.AppImage': /Linux|发行版|免安装/i,
      'macos_arm64.dmg': /Apple|苹果|M 系列/i, 'macos_x64.dmg': /Intel/i, 'windows_x64_setup.exe': /Windows/i,
    };
    const files = Object.keys(systems).map(suffix => 'FreeMail_' + version + '_' + suffix);
    for (const file of files) await writeFile(path.join(packages, file), file);
    await checksums(version, packages);
    const log = path.join(dir, 'published-args');
    assert.throws(() => publish(version, 'yes'));
    await assert.rejects(readFile(log), { code: 'ENOENT' });
    assert.equal(git('ls-remote', '--tags', 'origin', 'refs/tags/v' + version), '');
    publish(version);
    // Release 正文是一个含换行的参数，以 NUL 记录真实 argv 边界。
    const args = (await readFile(log, 'utf8')).split('\0').slice(0, -1);
    assert.deepEqual(args.slice(0, 3), ['release', 'create', 'v' + version]);
    assert.equal(args.includes('--verify-tag'), true);
    assert.equal(args.includes('--prerelease'), version.includes('-'));
    assert.equal(args.includes('--latest=false'), version.includes('-'));
    assert.deepEqual(args.filter(a => a.startsWith('packages/')).sort(), [...files, 'SHA256SUMS'].map(f => 'packages/' + f).sort());
    assert.ok(args.includes('--generate-notes'), '下载指南不替代 GitHub 自动变更记录');
    assert.ok(args.includes('--notes'), '下载指南必须作为 Release 正文发布');
    const notes = args[args.indexOf('--notes') + 1];
    assert.ok(notes.includes('xattr -d com.apple.quarantine "/Applications/FreeMail.app"\nopen "/Applications/FreeMail.app"'), '发布页保留仅针对 FreeMail 的 macOS 首次启动命令');
    const base = `https://github.com/fixture/no-network/releases/download/v${version}/`;
    const urls = [...notes.matchAll(/\]\((https:\/\/[^)\s]+\/releases\/download\/[^)\s]+)\)/g)].map(m => m[1]);
    assert.deepEqual([...new Set(urls)].sort(), [...files, 'SHA256SUMS'].map(f => base + f).sort());
    for (const [suffix, label] of Object.entries(systems)) {
      const file = `FreeMail_${version}_${suffix}`;
      const row = notes.split('\n').find(line => line.includes(`(${base}${file})`));
      assert.match(row.replaceAll(file, ''), label, `为 ${file} 标明对应的系统或芯片`);
    }
    await rm(log);
    await writeFile(path.join(packages, files[0]), 'corrupt');
    assert.throws(() => publish(version));
    await assert.rejects(readFile(log), { code: 'ENOENT' });
  }
});

test('自动创建精确提交的标签，匹配附注标签，绝不改写不同提交的标签', async t => {
  const dir = await mkdtemp(path.join(tmpdir(), 'freemail-tag-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const git = (...args) => execFileSync('git', ['-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
    '-c', 'commit.gpgsign=false', '-c', 'tag.gpgsign=false', ...args], { cwd: dir, encoding: 'utf8' }).trim();
  // 只在临时目录内创建仓库、提交和标签，不会访问 GitHub。
  git('init', '-q', '--initial-branch=main');
  git('init', '-q', '--bare', 'target.git');
  git('commit', '-q', '--allow-empty', '-m', 'first');
  const first = git('rev-parse', 'HEAD');
  git('commit', '-q', '--allow-empty', '-m', 'next');
  const next = git('rev-parse', 'HEAD');
  ensureTag(v, first, './target.git', dir);
  const bare = (...args) => git('--git-dir=target.git', ...args);
  assert.equal(bare('rev-parse', 'refs/tags/v' + v), first);
  ensureTag(v, first, './target.git', dir);
  assert.throws(() => ensureTag(v, next, './target.git', dir), /与构建提交不同/);
  assert.equal(bare('rev-parse', 'refs/tags/v' + v), first);
  git('tag', '-a', 'v2.0.0', next, '-m', 'annotated');
  git('push', '-q', './target.git', 'refs/tags/v2.0.0');
  ensureTag('2.0.0', next, './target.git', dir);
  assert.notEqual(bare('rev-parse', 'v2.0.0'), next);
  assert.equal(bare('rev-parse', 'v2.0.0^{}'), next);
});

test('四种目标生成五个架构可区分的安装包，逐个计算标准 SHA256SUMS', async t => {
  const { output, bundle, build } = await fixtures(t);
  const assets = [
    ['linux_x64', 'deb/FreeMail_1.2.3_amd64.deb', 'appimage/FreeMail_1.2.3_amd64.AppImage'],
    ['macos_arm64', 'dmg/FreeMail_1.2.3_aarch64.dmg'],
    ['macos_x64', 'dmg/FreeMail_1.2.3_x64.dmg'],
    ['windows_x64', 'nsis/FreeMail_1.2.3_x64-setup.exe'],
  ];
  for (const [platform, ...names] of assets) {
    for (const name of names) await bundle(name, Buffer.from('fixture ' + name));
    await build(platform);
    // 和矩阵任务一样，每个目标分别在干净的 bundle 目录中构建。
    await rm(path.join(output, '../bundle'), { recursive: true });
  }
  assert.deepEqual((await readdir(output)).sort(), [
    'FreeMail_1.2.3_linux_x64.AppImage', 'FreeMail_1.2.3_linux_x64.deb',
    'FreeMail_1.2.3_macos_arm64.dmg', 'FreeMail_1.2.3_macos_x64.dmg', 'FreeMail_1.2.3_windows_x64_setup.exe',
  ]);
  await checksums(v, output);
  for (const line of (await readFile(path.join(output, 'SHA256SUMS'), 'utf8')).trimEnd().split('\n')) {
    const [expected, name] = line.split('  ');
    assert.equal(createHash('sha256').update(await readFile(path.join(output, name))).digest('hex'), expected);
  }
});

test('漏包、空包、旧版本、重复包或无关文件时拒绝作为完整版本发布', async t => {
  const { output, bundle, build } = await fixtures(t);
  await assert.rejects(build('linux_x64'));
  await bundle('dmg/FreeMail_1.2.3_x64.dmg', '');
  await assert.rejects(build('macos_x64'));
  await bundle('dmg/FreeMail_1.2.3_x64.dmg', 'ok');
  await build('macos_x64');
  await assert.rejects(checksums(v, output));
  await bundle('dmg/Other_1.2.3_x64.dmg', 'duplicate');
  await assert.rejects(build('macos_x64'));
  await bundle('nsis/FreeMail_1.2.2_x64-setup.exe', 'old');
  await assert.rejects(build('windows_x64'));
  await writeFile(path.join(output, 'unrelated.txt'), 'not for publication');
  await assert.rejects(checksums(v, output));
});

test('拒绝将其他产品、错误架构或非 NSIS 安装程序重新标记成对应平台的安装包', async t => {
  for (const [platform, name] of [
    ['macos_arm64', 'dmg/FreeMail_1.2.3_x64.dmg'],
    ['macos_x64', 'dmg/FreeMail_1.2.3_aarch64.dmg'],
    ['macos_x64', 'dmg/OtherProduct_1.2.3_x64.dmg'],
    ['linux_x64', 'deb/FreeMail_1.2.3_arm64.deb'],
    ['linux_x64', 'appimage/FreeMail_1.2.3_aarch64.AppImage'],
    ['windows_x64', 'nsis/FreeMail_1.2.3_arm64-setup.exe'],
    ['windows_x64', 'nsis/FreeMail_1.2.3_x64.exe'],
  ]) {
    const { bundle, build } = await fixtures(t);
    if (name.startsWith('appimage/')) await bundle('deb/FreeMail_1.2.3_amd64.deb', 'ok');
    await bundle(name, 'wrong');
    await assert.rejects(build(platform), /应包含唯一安装包/);
  }
});
