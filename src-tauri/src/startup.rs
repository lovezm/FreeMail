//! 启动失败时的说明页：打开数据库、升级结构、读钥匙串任何一步出错，程序不再直接退出，
//! 而是照常开窗，由界面显示原因、处理办法和几个按钮（重试、显示数据目录、复制诊断信息、退出）。
//!
//! 交给界面的说明里，家目录一律换成 ~，原始说明里的数据目录整段换成「[数据目录]」，数据目录的真实路径只留在外壳。
//! 下面三个动作只在启动失败时可用，正常运行时一律拒绝。

use std::path::{Path, PathBuf};

use freemail_core::Error;
use freemail_core::store::{UpgradeCopyInfo, rollback_copies, schema_version};
use serde::Serialize;
use tauri::{AppHandle, Manager};
use tauri_plugin_opener::OpenerExt;

use crate::dto::AppError;

type CommandResult<T> = Result<T, AppError>;

/// 原始说明里的数据目录换成这几个字：说明页上另有一栏写数据目录（家目录换成 ~），诊断信息里不带。
/// 数据目录不在家目录下（文件夹重定向、网络共享）时也遮得住
const DATA_DIR_MARK: &str = "[数据目录]";

/// 启动失败的情况。字段与 `src/ipc/types.ts` 的 `StartupFailure` 一一对应。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupFailure {
    /// 说明页按哪一类写原因：见 `Error::startup_kind`；主密钥用的是数据目录里的 master.key 时，
    /// 钥匙串类改成 key_file，取不到密钥改成 key_file_missing。拿不到数据目录时是 other
    pub kind: &'static str,
    /// `Error::code()`；拿不到数据目录时是 data_dir
    pub code: &'static str,
    /// 原始说明，数据目录已换成「[数据目录]」，家目录已换成 ~
    pub detail: String,
    /// 数据目录，家目录已换成 ~；拿不到数据目录时为空
    pub data_dir: Option<String>,
    /// 数据目录的真实路径，只留在外壳，不交给界面
    #[serde(skip)]
    pub data_path: Option<PathBuf>,
    /// 库里的结构版本：库比程序新时是库的版本，升级没成功时是升级前的版本
    pub found_version: Option<usize>,
    /// 当前程序支持到的结构版本
    pub supported_version: usize,
    /// 升级失败时刚留下的副本目录名
    pub kept_copy: Option<String>,
    /// 库比程序新时，数据目录里可以退回的升级前副本
    pub copies: Vec<UpgradeCopyInfo>,
    pub app_version: String,
    pub os: &'static str,
    pub arch: &'static str,
}

impl StartupFailure {
    /// 打开数据目录出错时的说明。`key_file`：主密钥放在数据目录里的 master.key，不在系统的密钥存储里
    /// （和 `state::uses_key_file` 同一个判断）。这时钥匙串类的错误只可能是这个文件的内容不对，
    /// 取不到密钥就是这个文件不在了。
    pub fn from_error(error: &Error, data_dir: &Path, key_file: bool, home: Option<&Path>, app_version: &str) -> Self {
        let kind = match error.startup_kind() {
            "keyring" if key_file => "key_file",
            "key_missing" if key_file => "key_file_missing",
            kind => kind,
        };
        let (found_version, kept_copy, copies) = match error {
            Error::SchemaNewer { found, .. } => (Some(*found), None, rollback_copies(data_dir)),
            Error::UpgradeCopy { version, .. } => (Some(*version), None, Vec::new()),
            Error::UpgradeFailed { from, kept, .. } => (Some(*from), Some(kept.clone()), Vec::new()),
            _ => (None, None, Vec::new()),
        };
        Self {
            kind,
            code: error.code(),
            detail: redact(&replace_path(&error.to_string(), &data_dir.to_string_lossy(), DATA_DIR_MARK), home),
            data_dir: Some(redact(&data_dir.to_string_lossy(), home)),
            data_path: Some(data_dir.to_path_buf()),
            found_version,
            supported_version: schema_version(),
            kept_copy,
            copies,
            app_version: app_version.to_owned(),
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
        }
    }

    /// 连数据目录在哪都拿不到时的说明。
    pub fn without_data_dir(reason: &str, home: Option<&Path>, app_version: &str) -> Self {
        Self {
            kind: "other",
            code: "data_dir",
            detail: redact(reason, home),
            data_dir: None,
            data_path: None,
            found_version: None,
            supported_version: schema_version(),
            kept_copy: None,
            copies: Vec::new(),
            app_version: app_version.to_owned(),
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
        }
    }
}

fn redact(text: &str, home: Option<&Path>) -> String {
    match home {
        Some(home) => redact_home(text, &home.to_string_lossy()),
        None => text.to_owned(),
    }
}

/// 路径里会出现、算作同一段名字的字符：紧挨在要换的路径前后时说明不是同一段路径，不换。
fn name_char(c: char) -> bool {
    c.is_alphanumeric() || "._-+~$".contains(c)
}

/// 把文字里的家目录换成 ~，写法见 `replace_path`。
pub(crate) fn redact_home(text: &str, home: &str) -> String {
    replace_path(text, home, "~")
}

/// 把文字里的路径 `path` 整段换成 `with`。依次认原样、反斜杠换成正斜杠、正斜杠换成反斜杠，
/// 以及按转义写法输出的（`{:?}`，反斜杠成双；tempfile 等库报错时这样带出路径，Windows 上常见）四种写法；
/// ASCII 字母不分大小写（Windows 的路径不分）。只换整段：前后紧挨着名字里的字符时不换，
/// 所以路径是 /Users/al 时不会去换 /Users/alice。路径为空或者是根目录时原样返回。
fn replace_path(text: &str, path: &str, with: &str) -> String {
    let path = path.trim_end_matches(['/', '\\']);
    if path.chars().count() <= 3 {
        return text.to_owned();
    }
    let mut forms = vec![path.to_owned(), path.replace('\\', "/"), path.replace('/', "\\"), path.replace('\\', "\\\\")];
    forms.sort();
    forms.dedup();
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while let Some(c) = text[i..].chars().next() {
        let at_start = text[..i].chars().next_back().is_none_or(|before| !name_char(before));
        let matched = forms.iter().map(String::as_bytes).find(|form| {
            let end = i + form.len();
            at_start
                && end <= bytes.len()
                && bytes[i..end].eq_ignore_ascii_case(form)
                && text.is_char_boundary(end)
                && text[end..].chars().next().is_none_or(|after| !name_char(after))
        });
        match matched {
            Some(form) => {
                out.push_str(with);
                i += form.len();
            }
            None => {
                out.push(c);
                i += c.len_utf8();
            }
        }
    }
    out
}

/// 「显示数据目录」时在访达或资源管理器里选中什么：数据目录里有 freemail.db 就选中它，打开的就是数据目录本身；
/// 否则选中数据目录；数据目录还不存在时一层层往上，找最近一层存在的上级目录。
pub(crate) fn reveal_target(dir: &Path) -> Option<PathBuf> {
    let db = dir.join("freemail.db");
    if db.is_file() {
        return Some(db);
    }
    dir.ancestors().find(|path| !path.as_os_str().is_empty() && path.is_dir()).map(Path::to_path_buf)
}

/// 在访达或资源管理器里显示数据目录（选中什么见 `reveal_target`）。只打开，不改动任何东西。
/// 启动失败的说明页和正常运行时的 `data_dir_reveal` 共用。
pub(crate) fn reveal_data_dir(app: &AppHandle, dir: &Path) -> CommandResult<()> {
    let target = reveal_target(dir).ok_or_else(|| AppError::new("not_found", "不知道数据目录在哪里"))?;
    app.opener().reveal_item_in_dir(target).map_err(|_| AppError::new("io", "没能打开数据目录"))
}

/// 重试、显示数据目录、退出只在启动失败时可用。
fn ensure_failed(failure: Option<&StartupFailure>) -> CommandResult<&StartupFailure> {
    failure.ok_or_else(|| AppError::new("invalid", "程序已经正常启动，不需要这个操作"))
}

/// 启动失败的情况；正常启动时为空。必须是同步命令：同步命令在主线程上执行，一定排在 setup 之后。
#[tauri::command]
pub fn startup_failure(app: AppHandle) -> Option<StartupFailure> {
    app.try_state::<StartupFailure>().map(|failure| failure.inner().clone())
}

/// 重新启动程序再试一次。
#[tauri::command]
pub fn startup_restart(app: AppHandle) -> CommandResult<()> {
    ensure_failed(app.try_state::<StartupFailure>().as_deref())?;
    app.request_restart();
    Ok(())
}

/// 在访达（资源管理器）里显示数据目录。
#[tauri::command]
pub fn startup_reveal_data_dir(app: AppHandle) -> CommandResult<()> {
    let failure = app.try_state::<StartupFailure>();
    let failure = ensure_failed(failure.as_deref())?;
    let dir = failure.data_path.as_deref().ok_or_else(|| AppError::new("not_found", "不知道数据目录在哪里"))?;
    reveal_data_dir(&app, dir)
}

/// 退出程序。界面没有关窗的权限，也没装 process 插件，所以由外壳来退。
#[tauri::command]
pub fn startup_quit(app: AppHandle) -> CommandResult<()> {
    ensure_failed(app.try_state::<StartupFailure>().as_deref())?;
    app.exit(0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 家目录换成波浪号且只换整段() {
        assert_eq!(redact_home("/Users/alice/Library/x.db 打不开", "/Users/alice"), "~/Library/x.db 打不开");
        assert_eq!(redact_home("无法打开 /home/alice/.local/share/a", "/home/alice/"), "无法打开 ~/.local/share/a");
        let windows = r"C:\Users\Alice";
        assert_eq!(redact_home(r"C:\Users\Alice\AppData\Roaming\x", windows), r"~\AppData\Roaming\x");
        assert_eq!(redact_home(r"c:\users\alice\AppData", windows), r"~\AppData", "Windows 不分大小写");
        assert_eq!(redact_home("C:/Users/Alice/AppData", windows), "~/AppData", "正斜杠写法");
        assert_eq!(redact_home(r"\\?\C:\Users\Alice\x", windows), r"\\?\~\x");
        assert_eq!(
            redact_home("从 /Users/alice/a 复制到 \"/Users/alice\"，再到 /Users/alice", "/Users/alice"),
            "从 ~/a 复制到 \"~\"，再到 ~",
            "多处都换，引号、标点、结尾也算整段"
        );
        assert_eq!(redact_home("/Users/alicex/a", "/Users/alice"), "/Users/alicex/a", "名字更长的别人不换");
        assert_eq!(redact_home("/Users/alice.old/a", "/Users/alice"), "/Users/alice.old/a");
        assert_eq!(redact_home("/data/Users/alice/a", "/Users/alice"), "/data/Users/alice/a", "别的目录下的同名路径不换");
        assert_eq!(redact_home("x/home/alice", "/home/alice"), "x/home/alice", "前面紧挨着名字时不是同一段路径");
        assert_eq!(redact_home("/Users/张三/数据", "/Users/张三"), "~/数据");
        assert_eq!(redact_home("/Users/张三丰/数据", "/Users/张三"), "/Users/张三丰/数据");
        assert_eq!(redact_home("/Users/alice/a", ""), "/Users/alice/a");
        assert_eq!(redact_home("/Users/alice/a", "/"), "/Users/alice/a");
        assert_eq!(redact_home(r"C:\x", r"C:\"), r"C:\x");
        // 按转义写法输出的路径（tempfile 的「at path "…"」）：反斜杠成双，用户名里带空格、单引号也整段换掉
        for name in ["Alice", "Alice Smith", "O'Brien"] {
            let home = format!(r"C:\Users\{name}");
            let text = format!("拒绝访问。 (os error 5) at path {:?}", Path::new(&format!(r"{home}\AppData\Roaming\upgrade-tmp-AbC123")));
            let shown = redact_home(&text, &home);
            assert!(!shown.contains(name), "{shown}");
            assert!(shown.ends_with(r#"at path "~\\AppData\\Roaming\\upgrade-tmp-AbC123""#), "{shown}");
        }
    }

    fn sample(kind: &'static str) -> StartupFailure {
        StartupFailure { kind, ..StartupFailure::without_data_dir("x", None, "0.1.0") }
    }

    #[test]
    fn 非失败状态下三个动作都被拒绝() {
        let refused = ensure_failed(None).unwrap_err();
        assert_eq!(refused.code, "invalid");
        let failure = sample("keyring");
        assert_eq!(ensure_failed(Some(&failure)).unwrap().kind, "keyring");
    }

    #[test]
    fn 显示数据目录选中数据库文件且目录不在时退到最近一层上级() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let missing = data.join("a").join("b");
        assert_eq!(reveal_target(&missing).as_deref(), Some(dir.path()), "都不在时退到存在的上级");
        std::fs::create_dir(&data).unwrap();
        assert_eq!(reveal_target(&data).as_deref(), Some(data.as_path()), "没有数据库文件时选中目录");
        std::fs::write(data.join("freemail.db"), b"x").unwrap();
        assert_eq!(reveal_target(&data), Some(data.join("freemail.db")), "有数据库文件时选中它");
        assert_eq!(reveal_target(&missing).as_deref(), Some(data.as_path()));
    }

    fn fake_copy(dir: &Path, name: &str) {
        std::fs::create_dir_all(dir.join(name)).unwrap();
        std::fs::write(dir.join(name).join("freemail.db"), b"x").unwrap();
    }

    #[test]
    fn 按错误构造说明页内容() {
        let home = tempfile::tempdir().unwrap();
        let data = home.path().join("data");
        let supported = schema_version();
        fake_copy(&data, &format!("pre-upgrade-v{supported}-20261210-091500"));
        fake_copy(&data, &format!("pre-upgrade-v{}-20261120-203000", supported - 1));
        fake_copy(&data, &format!("pre-upgrade-v{}-20261212-000000", supported + 1));

        let newer = Error::SchemaNewer { found: supported + 1, supported };
        let failure = StartupFailure::from_error(&newer, &data, false, Some(home.path()), "0.2.0");
        assert_eq!((failure.kind, failure.code), ("schema_newer", "schema_newer"));
        assert_eq!((failure.found_version, failure.supported_version), (Some(supported + 1), supported));
        let names: Vec<&str> = failure.copies.iter().map(|copy| copy.name.as_str()).collect();
        assert_eq!(
            names,
            [format!("pre-upgrade-v{supported}-20261210-091500"), format!("pre-upgrade-v{}-20261120-203000", supported - 1)],
            "比程序新的副本不列"
        );
        assert!(failure.copies[0].same_version && !failure.copies[1].same_version);
        let shown = failure.data_dir.as_deref().unwrap();
        assert!(shown.starts_with('~') && shown.ends_with("data"), "{shown}");
        assert_eq!(failure.data_path.as_deref(), Some(data.as_path()));
        assert_eq!((failure.app_version.as_str(), failure.os), ("0.2.0", std::env::consts::OS));

        let json = serde_json::to_value(&failure).unwrap();
        assert!(json.get("dataPath").is_none(), "真实路径不交给界面：{json}");
        for key in ["kind", "code", "detail", "dataDir", "foundVersion", "supportedVersion", "keptCopy", "copies", "appVersion", "os", "arch"] {
            assert!(json.get(key).is_some(), "缺 {key}：{json}");
        }
        assert_eq!(json["copies"][0]["sameVersion"], true);
        assert_eq!(json["copies"][0]["createdAt"], "2026-12-10 09:15:00");
        assert!(!json.to_string().contains(&*home.path().to_string_lossy()), "{json}");

        let failed = Error::UpgradeFailed {
            from: supported - 1,
            to: supported,
            kept: "pre-upgrade-v20-20261213-101500".into(),
            reason: Box::new(Error::Invalid("脚本出错".into())),
        };
        let failure = StartupFailure::from_error(&failed, &data, false, Some(home.path()), "0.2.0");
        assert_eq!((failure.kind, failure.found_version), ("upgrade_failed", Some(supported - 1)));
        assert_eq!(failure.kept_copy.as_deref(), Some("pre-upgrade-v20-20261213-101500"));
        assert!(failure.copies.is_empty());

        let copy = Error::UpgradeCopy { version: 20, reason: Box::new(Error::Invalid("磁盘满了".into())) };
        let failure = StartupFailure::from_error(&copy, &data, false, Some(home.path()), "0.2.0");
        assert_eq!((failure.kind, failure.found_version, failure.kept_copy), ("upgrade_copy", Some(20), None));

        // 钥匙串类：主密钥在系统的密钥存储里时按钥匙串说，在数据目录的 master.key 里时按密钥文件说
        let keyring = Error::Keyring("用户拒绝了授权".into());
        assert_eq!(StartupFailure::from_error(&keyring, &data, false, None, "0.2.0").kind, "keyring");
        let short = Error::Keyring("主密钥长度应为 32 字节，实际为 0 字节".into());
        let failure = StartupFailure::from_error(&short, &data, true, None, "0.2.0");
        assert_eq!((failure.kind, failure.code), ("key_file", "keyring"));
        assert_eq!(StartupFailure::from_error(&newer, &data, true, None, "0.2.0").kind, "schema_newer", "别的类不受影响");

        // 取不到主密钥：钥匙串里没有这一条按钥匙串说，master.key 不在按密钥文件说；对不上的不分
        let missing = StartupFailure::from_error(&Error::KeyMissing, &data, false, None, "0.2.0");
        assert_eq!((missing.kind, missing.code), ("key_missing", "key_missing"));
        let missing = StartupFailure::from_error(&Error::KeyMissing, &data, true, None, "0.2.0");
        assert_eq!((missing.kind, missing.code), ("key_file_missing", "key_missing"));
        for key_file in [false, true] {
            let mismatch = StartupFailure::from_error(&Error::KeyMismatch, &data, key_file, None, "0.2.0");
            assert_eq!((mismatch.kind, mismatch.code), ("key_mismatch", "key_mismatch"));
        }

        // 原始说明里的数据目录整段换掉，家目录换成 ~
        let io = Error::Io(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("{} 拒绝访问，{} 也是", data.join("freemail.db").display(), home.path().join("other").display()),
        ));
        let failure = StartupFailure::from_error(&io, &data, false, Some(home.path()), "0.2.0");
        assert_eq!(failure.kind, "storage");
        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(failure.detail, format!("读写文件失败：[数据目录]{sep}freemail.db 拒绝访问，~{sep}other 也是"));
        // 数据目录不在家目录下（文件夹重定向、网络共享），转义写法也算
        let share = Path::new(r"\\server\share\Alice Smith\FreeMail");
        let io = Error::Io(std::io::Error::other(format!("拒绝访问 at path {:?}", share.join("upgrade-tmp-x"))));
        let failure = StartupFailure::from_error(&io, share, false, Some(home.path()), "0.2.0");
        assert!(!failure.detail.contains("Alice") && failure.detail.contains("[数据目录]"), "{}", failure.detail);

        let unknown = StartupFailure::without_data_dir(&format!("{}/x 找不到", home.path().display()), Some(home.path()), "0.2.0");
        assert_eq!((unknown.kind, unknown.code, unknown.data_dir), ("other", "data_dir", None));
        assert_eq!(unknown.detail, "~/x 找不到");
    }
}
