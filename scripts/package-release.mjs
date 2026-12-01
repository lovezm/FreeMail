// 发布流程只接收指定 bundle 子目录中的安装包，不打包工作区或本机数据。
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { createReadStream } from 'node:fs';
import { copyFile, lstat, mkdir, readdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const root = fileURLToPath(new URL('../', import.meta.url));
// 每种打包器的原始文件名不同（Tauri CLI 2.13）。必须先核对原架构，再重命名为发布资产。
const formats = {
  linux_x64: [['deb', '.deb', 'amd64'], ['appimage', '.AppImage', 'amd64']],
  macos_arm64: [['dmg', '.dmg', 'aarch64']],
  macos_x64: [['dmg', '.dmg', 'x64']],
  windows_x64: [['nsis', '.exe', 'x64-setup']],
};

export function detectVersion() {
  // Cargo 已解析 workspace.package.version 的继承，无需再解析 TOML 或维护第二个版本号。
  const result = JSON.parse(execFileSync('cargo', ['metadata', '--no-deps', '--locked', '--format-version', '1'], { cwd: root, encoding: 'utf8' }));
  const app = result.packages.find(p => path.resolve(p.manifest_path) === path.join(root, 'src-tauri', 'Cargo.toml'));
  if (!app) throw Error('Cargo 工作区未包含桌面应用');
  return app.version;
}

export function validateVersion(version) {
  // Cargo 已验证 SemVer；这里另外限制用于文件名、Git 标签和工作流输出的输入字符。
  if (!/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/.test(version)) throw Error('版本格式错误');
  return version;
}

// 手动运行可从任意分支发起。决不移动已有标签，也不把已发生变化的分支 HEAD 当作构建提交。
export function ensureTag(version, commit, remote, cwd = process.cwd()) {
  const ref = 'refs/tags/v' + validateVersion(version);
  if (!/^[0-9a-f]{40}$/.test(commit)) throw Error('发布需要完整的构建提交 SHA');
  const git = (...args) => execFileSync('git', args, { cwd, encoding: 'utf8' }).trim();
  const readTag = () => {
    // ls-remote 会把附注标签的目标列为 ^{}，普通标签直接指向提交；网络失败单独报错。
    const output = git('ls-remote', '--tags', '--', remote, ref, ref + '^{}');
    const refs = new Map(output.split('\n').map(line => line.split('\t').reverse()));
    return refs.get(ref + '^{}') ?? refs.get(ref);
  };
  if (!readTag()) {
    // 不带 --force；其他进程争抢同一个标签时，Git 会拒绝覆盖。
    git('push', '--', remote, commit + ':' + ref);
  }
  if (readTag() !== commit) throw Error(`${ref} 与构建提交不同；请提高版本号后重新发布`);
}

function assetName(version, platform, extension) {
  return `FreeMail_${version}_${platform}${extension === '.exe' ? '_setup' : ''}${extension}`;
}

function downloadGuide(version, repo) {
  validateVersion(version);
  if (!/^[\w-]+\/[\w.-]+$/.test(repo) || /^\.{1,2}$/.test(repo.split('/')[1])) throw Error('需要 GitHub 的 owner/repo');
  const root = `https://github.com/${repo}`;
  const tag = encodeURIComponent('v' + version);
  const link = file => `[${file}](${root}/releases/download/${tag}/${encodeURIComponent(file)})`;
  const windows = assetName(version, 'windows_x64', '.exe');
  const deb = assetName(version, 'linux_x64', '.deb');
  const image = assetName(version, 'linux_x64', '.AppImage');
  return `## 我该下载哪个安装包？

FreeMail **v${version}**：按下表点击一个文件即可，不用下载全部附件。页面底部的 **Source code (zip / tar.gz)** 是源代码，不是安装包。

| 我的电脑 | 点击下载 | 怎么安装 |
| --- | --- | --- |
| **Windows · x64**（Intel 或 AMD 的 64 位电脑） | ${link(windows)} | 双击安装程序，按向导完成安装。 |
| **Mac · Apple 芯片**（M 系列，如 M1、M2） | ${link(assetName(version, 'macos_arm64', '.dmg'))} | 打开磁盘映像，把 FreeMail 拖入「应用程序」。 |
| **Mac · Intel 处理器** | ${link(assetName(version, 'macos_x64', '.dmg'))} | 同样拖入「应用程序」；不要选 Apple 芯片版。 |
| **Linux · Debian / Ubuntu，x86_64** | ${link(deb)} | 希望通过系统软件包管理器安装时选它。 |
| **Linux · x86_64，需要免安装运行** | ${link(image)} | 适用于支持 AppImage 的桌面发行版；给文件执行权限后打开。 |

**不知道自己的芯片？** Windows 打开「设置 → 系统 → 关于」，查看「系统类型」是否为 x64 处理器；Mac 打开苹果菜单 →「关于本机」，显示 Apple M 系列选 Apple 芯片版，显示 Intel 选 Intel 版；Linux 在终端运行 \`uname -m\`，显示 \`x86_64\` 才选表里的 Linux 包。本次 Windows 和 Linux 仅提供 x64 安装包，没有原生 ARM 或 32 位版本。

**Linux 安装命令**（在下载目录中按所选格式执行一项）：
- 选了 Debian / Ubuntu 软件包：\`sudo apt install ./${deb}\`
- 选了 AppImage：\`chmod +x ./${image} && ./${image}\`

**Mac 首次打开：** 先按下方说明核对本页 DMG 的 SHA-256，再把 FreeMail 拖入「应用程序」并双击。当前版本未经 Apple 公证。若唯一提示是未知开发者，通常在「系统设置 → 隐私与安全性 → 仍要打开」确认即可。[Apple 官方说明](https://support.apple.com/en-us/102445)

若你信任此版本且已校验 DMG，也可以用终端移除**已安装的 FreeMail** 的下载隔离标记，再打开应用：

\`\`\`bash
xattr -d com.apple.quarantine "/Applications/FreeMail.app"
open "/Applications/FreeMail.app"
\`\`\`

无需 \`sudo\`，不用每次启动都执行。\`No such xattr\` 表示没有该标记。若校验不符或系统提示应用已损坏、将损害电脑，请停止，不要用上面的命令处理。

<details>
<summary>可选：怎样验证下载完整？</summary>

把 ${link('SHA256SUMS')} 与安装包放在同一目录，它是校验清单，不是安装包。在该目录打开终端：
- Windows（PowerShell）：运行 \`Get-FileHash -Algorithm SHA256 .\\${windows}\`，将结果与清单中该文件的散列值比较。
- macOS：运行 \`shasum -a 256 --check --ignore-missing SHA256SUMS\`。
- Linux：运行 \`sha256sum --check --ignore-missing SHA256SUMS\`。

Mac 和 Linux 应看到所下载的文件名后显示 \`OK\`。校验不一致请勿安装。

</details>

[中文安装与校验说明](${root}/blob/${tag}/README.md#安装与更新) · [English installation guide](${root}/blob/${tag}/README.en.md#install-and-check-for-updates)`;
}

async function requireFile(file) {
  const stat = await lstat(file);
  if (!stat.isFile() || !stat.size) throw Error('缺少有效的安装文件：' + file);
}

export async function stage(version, platform, bundleDir, output) {
  validateVersion(version);
  if (!Object.hasOwn(formats, platform)) throw Error('未知平台');
  await mkdir(output, { recursive: true });
  for (const [directory, extension, suffix] of formats[platform]) {
    const dir = path.join(bundleDir, directory);
    const matches = (await readdir(dir)).filter(n => n.endsWith(extension));
    const name = `FreeMail_${version}_${suffix}${extension}`;
    if (matches.length !== 1 || matches[0] !== name) throw Error(`${dir} 应包含唯一安装包 ${name}`);
    const source = path.join(dir, name);
    await requireFile(source);
    await copyFile(source, path.join(output, assetName(version, platform, extension)));
  }
}

export async function checksums(version, directory) {
  validateVersion(version);
  const expected = Object.entries(formats).flatMap(([platform, entries]) => entries.map(([, ext]) => assetName(version, platform, ext))).sort();
  const files = (await readdir(directory)).sort();
  if (files.length !== expected.length || files.some((name, i) => expected[i] !== name)) throw Error('正式发布需有且仅有四个目标平台的五个安装包');
  const lines = [];
  for (const name of expected) {
    const file = path.join(directory, name);
    await requireFile(file);
    const hash = createHash('sha256');
    for await (const chunk of createReadStream(file)) hash.update(chunk);
    lines.push(hash.digest('hex') + '  ' + name + '\n');
  }
  await writeFile(path.join(directory, 'SHA256SUMS'), lines.join(''), { flag: 'wx' });
}

if (process.argv[1] && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url) {
  const [action, ...args] = process.argv.slice(2);
  if (action === 'version' && args.length === 0) console.log(validateVersion(detectVersion()));
  else if (action === 'notes' && args.length === 2) console.log(downloadGuide(...args));
  else if (action === 'ensure-tag' && args.length === 3) ensureTag(...args);
  else if (action === 'stage' && args.length === 4) await stage(...args);
  else if (action === 'checksums' && args.length === 2) await checksums(...args);
  else throw Error('用法：version / notes 版本 owner/repo / stage 版本 平台 bundle目录 输出目录 / checksums 版本 安装包目录 / ensure-tag 版本 提交 仓库');
}
