//! 剪贴板历史的持久化：`clipboard.sqlite` + 图片文件目录。
//!
//! - 历史内容以 50 MB 为清理目标，最近三天和置顶条目不因体积被删除。
//! - 同内容（按 sha256 判重）再次复制时不新增行，而是把原行移到最前（`seq` 取新值），
//!   这样 `clipboard:<行 id>` 在整个生命周期内保持稳定。
//! - 图片落盘到 `clipboard-images/<hash>.<png|tiff>`，库里只存文件名。
//! - `pinned = 1` 的条目是用户置顶的：浏览时排在最前，按保留天数清理时跳过。旧库打开时自动补这一列。
//! - 文本条目的富文本表示（RTF / HTML / RTFD）存在 `clip_formats`，随条目级联删除；列表、搜索、去重只看纯文本。
//!   旧库打开时补建这张表，旧条目没有富文本表示，照常按纯文本写回。

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use rusqlite::{Connection, OptionalExtension as _, Row, params};
use sha2::{Digest as _, Sha256};

use crate::i18n::{tr, trf};

pub const DB_FILE: &str = "clipboard.sqlite";
pub const IMAGES_DIR: &str = "clipboard-images";
pub const MAX_BYTES: u64 = 50 * 1024 * 1024;
/// 单条文本的富文本表示合计上限。按 [`RICH_TYPES`] 的顺序收，放不下的那种表示整个丢掉（纯文本照常记录），
/// 免得一段带大图的 RTFD 把历史库撑大。
pub const RICH_MAX_BYTES: u64 = 1024 * 1024;
/// 采集并写回的富文本表示（UTI, 上报用的短名），按优先级排：RTF 绝大多数 Cocoa App 都认，
/// HTML 是浏览器 / Electron（VS Code、飞书）给的，RTFD 带内嵌图片、体积最大，放最后。
pub const RICH_TYPES: [(&str, &str); 3] = [
    ("public.rtf", "rtf"),
    ("public.html", "html"),
    ("com.apple.flat-rtfd", "rtfd"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Image,
    Files,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Image => "image",
            Kind::Files => "files",
        }
    }

    fn parse(text: &str) -> Result<Self> {
        Ok(match text {
            "text" => Kind::Text,
            "image" => Kind::Image,
            "files" => Kind::Files,
            other => bail!(trf!(
                "剪贴板库里有未知类型 {other:?}",
                "Unknown item type {other:?} in the clipboard database"
            )),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Tiff,
}

impl ImageFormat {
    pub fn ext(self) -> &'static str {
        match self {
            ImageFormat::Png => "png",
            ImageFormat::Tiff => "tiff",
        }
    }

    pub fn from_file_name(name: &str) -> Result<Self> {
        match Path::new(name).extension().and_then(|ext| ext.to_str()) {
            Some("png") => Ok(ImageFormat::Png),
            Some("tiff") => Ok(ImageFormat::Tiff),
            _ => bail!(trf!(
                "剪贴板图片 {name:?} 扩展名不是 png/tiff",
                "Clipboard image {name:?} isn’t a .png or .tiff file"
            )),
        }
    }
}

/// 一种富文本表示：pasteboard type（UTI）和原样的字节。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Format {
    pub uti: String,
    pub data: Vec<u8>,
}

/// 一次采集到的新内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NewClip {
    Text(String),
    /// 带富文本表示的文本：纯文本照常用来展示、搜索、去重，写回时连同这些表示一起写。
    RichText(String, Vec<Format>),
    Files(Vec<PathBuf>),
    Image {
        bytes: Vec<u8>,
        format: ImageFormat,
        width: u32,
        height: u32,
    },
}

/// 复制发生时的前台 App（NSPasteboard 不暴露写入者，只能这样推断）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub name: String,
    pub bundle_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: i64,
    pub kind: Kind,
    /// 文本：原文；文件：每行一个绝对路径；图片：图片目录下的文件名。
    /// `Store::load_all` 返回的是截断后的预览，`Store::get` 返回完整内容。
    pub content: String,
    /// 完整内容的字符数（截断前）。
    pub chars: usize,
    pub width: u32,
    pub height: u32,
    pub source: Option<Source>,
    /// 最近一次被复制（或被选中写回）的时间，Unix 毫秒。
    pub copied_at_ms: i64,
    /// 越大越新，决定历史顺序。
    pub seq: i64,
    /// 用户置顶：浏览时排最前，不受保留天数清理。
    pub pinned: bool,
}

impl Entry {
    /// 文件条目的全部路径，按复制顺序；其他类型为空。
    /// 按 `\n` 切、不用 `lines()`：后者会吞掉文件名结尾的 `\r`（自定义图标文件就叫 `Icon\r`）。
    pub fn file_paths(&self) -> impl Iterator<Item = &Path> {
        let content = match self.kind {
            Kind::Files => self.content.as_str(),
            Kind::Text | Kind::Image => "",
        };
        content.split_terminator('\n').map(Path::new)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Added {
    New,
    /// 已有相同内容，原行被移到最前。
    Moved,
}

pub struct Store {
    conn: Connection,
    images_dir: PathBuf,
    next_seq: i64,
}

const COLUMNS: &str = "id, kind, content, length(content), width, height, source_name, source_bundle, copied_at, seq, pinned";

impl Store {
    /// 打开（必要时创建）`<dir>/clipboard.sqlite` 与图片目录。
    pub fn open(dir: &Path) -> Result<Self> {
        let images_dir = dir.join(IMAGES_DIR);
        fs::create_dir_all(&images_dir).with_context(|| {
            trf!(
                "创建剪贴板图片目录 {}",
                "Couldn’t create the clipboard image folder {}",
                images_dir.display()
            )
        })?;
        let db_path = dir.join(DB_FILE);
        let conn = Connection::open(&db_path).with_context(|| {
            trf!(
                "打开剪贴板数据库 {}",
                "Couldn’t open the clipboard database {}",
                db_path.display()
            )
        })?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        // `clip_formats` 靠外键级联跟着条目删除（清理、删除、清空都只删 clips）。
        conn.pragma_update(None, "foreign_keys", true)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS clips (
                id            INTEGER PRIMARY KEY,
                kind          TEXT    NOT NULL,
                content       TEXT    NOT NULL,
                hash          TEXT    NOT NULL UNIQUE,
                width         INTEGER NOT NULL DEFAULT 0,
                height        INTEGER NOT NULL DEFAULT 0,
                source_name   TEXT,
                source_bundle TEXT,
                copied_at     INTEGER NOT NULL,
                seq           INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS clips_seq ON clips(seq DESC);
            CREATE TABLE IF NOT EXISTS skipped_copies (
                copied_at INTEGER NOT NULL,
                kind      TEXT    NOT NULL,
                bytes     INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS clip_formats (
                clip_id INTEGER NOT NULL REFERENCES clips(id) ON DELETE CASCADE,
                uti     TEXT    NOT NULL,
                data    BLOB    NOT NULL,
                PRIMARY KEY (clip_id, uti)
            );",
        )
        .context(tr(
            "初始化剪贴板数据库表",
            "Couldn’t set up the clipboard database tables",
        ))?;
        add_pinned_column(&conn)?;
        let max_seq: i64 =
            conn.query_row("SELECT COALESCE(MAX(seq), 0) FROM clips", [], |row| {
                row.get(0)
            })?;
        Ok(Self {
            conn,
            images_dir,
            next_seq: max_seq + 1,
        })
    }

    /// 记录一次复制。相同内容不新增，而是移到最前；`source` 为 `None` 时保留原来源。
    /// 富文本表示以最近这次复制为准（同样的字这次是从纯文本编辑器复制的，就不再带格式）。
    pub fn add(
        &mut self,
        clip: NewClip,
        source: Option<&Source>,
        now_ms: i64,
    ) -> Result<(Entry, Added)> {
        let mut formats = Vec::new();
        let (kind, content, hash, width, height) = match clip {
            NewClip::Text(text) => {
                let hash = digest(Kind::Text, text.as_bytes());
                (Kind::Text, text, hash, 0, 0)
            }
            NewClip::RichText(text, rich) => {
                formats = rich;
                let hash = digest(Kind::Text, text.as_bytes());
                (Kind::Text, text, hash, 0, 0)
            }
            NewClip::Files(paths) => {
                let lines: Vec<String> = paths
                    .iter()
                    .map(|path| path.to_string_lossy().into_owned())
                    .collect();
                let content = lines.join("\n");
                let hash = digest(Kind::Files, content.as_bytes());
                (Kind::Files, content, hash, 0, 0)
            }
            NewClip::Image {
                bytes,
                format,
                width,
                height,
            } => {
                let hash = digest(Kind::Image, &bytes);
                let name = format!("{}.{}", &hash[..32], format.ext());
                self.write_image(&name, &bytes)?;
                (Kind::Image, name, hash, width, height)
            }
        };

        let seq = self.next_seq;
        let (source_name, source_bundle) = match source {
            Some(source) => (Some(source.name.as_str()), source.bundle_id.as_deref()),
            None => (None, None),
        };
        let transaction = self.conn.transaction()?;
        let existing: Option<i64> = transaction
            .query_row("SELECT id FROM clips WHERE hash = ?1", [&hash], |row| {
                row.get(0)
            })
            .optional()?;
        let (id, added) = match existing {
            Some(id) => {
                if source.is_some() {
                    transaction.execute(
                        "UPDATE clips SET seq = ?1, copied_at = ?2, source_name = ?3, source_bundle = ?4 WHERE id = ?5",
                        params![seq, now_ms, source_name, source_bundle, id],
                    )?;
                } else {
                    transaction.execute(
                        "UPDATE clips SET seq = ?1, copied_at = ?2 WHERE id = ?3",
                        params![seq, now_ms, id],
                    )?;
                }
                transaction.execute("DELETE FROM clip_formats WHERE clip_id = ?1", [id])?;
                (id, Added::Moved)
            }
            None => {
                transaction.execute(
                    "INSERT INTO clips (kind, content, hash, width, height, source_name, source_bundle, copied_at, seq)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        kind.as_str(),
                        content,
                        hash,
                        width,
                        height,
                        source_name,
                        source_bundle,
                        now_ms,
                        seq
                    ],
                )?;
                (transaction.last_insert_rowid(), Added::New)
            }
        };
        for format in &formats {
            transaction.execute(
                "INSERT INTO clip_formats (clip_id, uti, data) VALUES (?1, ?2, ?3)",
                params![id, format.uti, format.data],
            )?;
        }
        transaction
            .commit()
            .context(tr("保存剪贴板记录", "Couldn’t save the clipboard item"))?;
        self.next_seq += 1;
        let entry = self.get(id)?.with_context(|| {
            trf!(
                "剪贴板第 {id} 条写入后读不回来",
                "Clipboard item #{id} couldn’t be read back after saving"
            )
        })?;
        Ok((entry, added))
    }

    /// 把某条移到最前（用户从历史里选中写回时调用）。
    pub fn touch(&mut self, id: i64, now_ms: i64) -> Result<Entry> {
        let changed = self.conn.execute(
            "UPDATE clips SET seq = ?1, copied_at = ?2 WHERE id = ?3",
            params![self.next_seq, now_ms, id],
        )?;
        anyhow::ensure!(
            changed == 1,
            trf!(
                "剪贴板历史里没有第 {id} 条",
                "Clipboard history has no item #{id}"
            )
        );
        self.next_seq += 1;
        self.get(id)?.with_context(|| {
            trf!(
                "剪贴板第 {id} 条更新后读不回来",
                "Clipboard item #{id} couldn’t be read back after updating"
            )
        })
    }

    /// 置顶 / 取消置顶。
    pub fn set_pinned(&mut self, id: i64, pinned: bool) -> Result<Entry> {
        let changed = self.conn.execute(
            "UPDATE clips SET pinned = ?1 WHERE id = ?2",
            params![pinned, id],
        )?;
        anyhow::ensure!(
            changed == 1,
            trf!(
                "剪贴板历史里没有第 {id} 条",
                "Clipboard history has no item #{id}"
            )
        );
        self.get(id)?.with_context(|| {
            trf!(
                "剪贴板第 {id} 条更新后读不回来",
                "Clipboard item #{id} couldn’t be read back after updating"
            )
        })
    }

    /// 完整内容。
    pub fn get(&self, id: i64) -> Result<Option<Entry>> {
        let sql = format!("SELECT {COLUMNS} FROM clips WHERE id = ?1");
        self.conn
            .query_row(&sql, [id], |row| Ok(raw_entry(row)))
            .optional()?
            .transpose()
    }

    /// 某条的富文本表示，按 [`RICH_TYPES`] 的顺序；旧条目和纯文本复制的条目为空。
    pub fn formats(&self, id: i64) -> Result<Vec<Format>> {
        let mut stmt = self
            .conn
            .prepare("SELECT uti, data FROM clip_formats WHERE clip_id = ?1")?;
        let mut formats = stmt
            .query_map([id], |row| {
                Ok(Format {
                    uti: row.get(0)?,
                    data: row.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
            .with_context(|| {
                trf!(
                    "读取剪贴板第 {id} 条的格式",
                    "Couldn’t read the formats of clipboard item #{id}"
                )
            })?;
        formats.sort_by_key(|format| {
            RICH_TYPES
                .iter()
                .position(|(uti, _)| *uti == format.uti)
                .unwrap_or(usize::MAX)
        });
        Ok(formats)
    }

    /// 全部历史，新的在前。文件路径供图片预览用，必须完整读出；其余内容按预览长度截断。
    pub fn load_all(&self, preview_chars: usize) -> Result<Vec<Entry>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, kind, CASE WHEN kind = 'files' THEN content ELSE substr(content, 1, ?1) END,
                    length(content), width, height, source_name, source_bundle, copied_at, seq, pinned
             FROM clips ORDER BY seq DESC",
        )?;
        let limit = i64::try_from(preview_chars).unwrap_or(i64::MAX);
        let rows = stmt.query_map([limit], |row| Ok(raw_entry(row)))?;
        let mut entries = Vec::new();
        for row in rows {
            entries.push(row??);
        }
        Ok(entries)
    }

    /// 删除一条；图片条目连同图片文件一起删。
    pub fn delete(&mut self, id: i64) -> Result<bool> {
        let Some(entry) = self.get(id)? else {
            return Ok(false);
        };
        self.conn.execute("DELETE FROM clips WHERE id = ?1", [id])?;
        if entry.kind == Kind::Image {
            remove_image(&self.image_path(&entry))?;
        }
        Ok(true)
    }

    /// 删除最近一次复制早于 `cutoff_ms` 的条目（保留天数到期），返回被删的 id。置顶的不删。
    pub fn prune_before(&mut self, cutoff_ms: i64) -> Result<Vec<i64>> {
        let expired = {
            let mut stmt = self.conn.prepare(
                "DELETE FROM clips WHERE copied_at < ?1 AND pinned = 0
                 RETURNING id, CASE WHEN kind = 'image' THEN content END",
            )?;
            let rows = stmt.query_map([cutoff_ms], |row| Ok((row.get(0)?, row.get(1)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        Ok(self.finish_prune(expired))
    }

    /// 超出内容预算时，从最旧的未置顶条目开始清理，保留 `cutoff_ms` 及之后的历史。
    pub fn prune_over_budget(&mut self, cutoff_ms: i64, budget: u64) -> Result<Vec<i64>> {
        let text_bytes: i64 = self.conn.query_row(
            "SELECT (SELECT COALESCE(SUM(octet_length(content)), 0) FROM clips WHERE kind != 'image')
                  + (SELECT COALESCE(SUM(length(data)), 0) FROM clip_formats)",
            [],
            |row| row.get(0),
        )?;
        let image_bytes: u64 = fs::read_dir(&self.images_dir)?
            .flatten()
            .filter_map(|entry| entry.metadata().ok())
            .filter(|metadata| metadata.is_file())
            .map(|metadata| metadata.len())
            .sum();
        let mut excess = (text_bytes as u64 + image_bytes).saturating_sub(budget);
        if excess == 0 {
            return Ok(Vec::new());
        }

        let transaction = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let retired = {
            let mut stmt = transaction.prepare(
                "SELECT id, CASE WHEN kind = 'image' THEN content END,
                        octet_length(content)
                          + (SELECT COALESCE(SUM(length(data)), 0) FROM clip_formats WHERE clip_id = clips.id)
                 FROM clips WHERE copied_at < ?1 AND pinned = 0 ORDER BY copied_at, seq, id",
            )?;
            let mut rows = stmt.query([cutoff_ms])?;
            let mut retired = Vec::new();
            while excess > 0 {
                let Some(row) = rows.next()? else {
                    break;
                };
                let image: Option<String> = row.get(1)?;
                let bytes = match &image {
                    Some(name) => fs::metadata(self.images_dir.join(name)).map_or(0, |m| m.len()),
                    None => row.get::<_, i64>(2)? as u64,
                };
                excess = excess.saturating_sub(bytes);
                retired.push((row.get(0)?, image));
            }
            retired
        };
        {
            let mut delete = transaction.prepare("DELETE FROM clips WHERE id = ?1")?;
            for (id, _) in &retired {
                delete.execute([id])?;
            }
        }
        transaction.commit()?;
        Ok(self.finish_prune(retired))
    }

    /// 记录跳过事件，仅保留时间、类型和字节数。
    pub fn log_oversize(&self, copied_at: i64, kind: &str, bytes: u64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO skipped_copies (copied_at, kind, bytes) VALUES (?1, ?2, ?3)",
            params![copied_at, kind, i64::try_from(bytes).unwrap_or(i64::MAX)],
        )?;
        Ok(())
    }

    pub fn prune_skip_log(&self, cutoff_ms: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM skipped_copies WHERE copied_at < ?1",
            [cutoff_ms],
        )?;
        Ok(())
    }

    fn finish_prune(&self, retired: Vec<(i64, Option<String>)>) -> Vec<i64> {
        retired
            .into_iter()
            .map(|(id, image)| {
                if let Some(image) = image
                    && let Err(err) = remove_image(&self.images_dir.join(image))
                {
                    eprintln!("helmp: {err:#}");
                }
                id
            })
            .collect()
    }

    /// 大量 SQLite 空页已可回收时才压缩文件，避免每次清理都重写数据库。
    pub fn reclaim_space(&self) -> Result<()> {
        let page_bytes: i64 = self
            .conn
            .pragma_query_value(None, "page_size", |row| row.get(0))?;
        let free_pages: i64 = self
            .conn
            .pragma_query_value(None, "freelist_count", |row| row.get(0))?;
        if free_pages * page_bytes >= MAX_BYTES as i64 / 5 {
            self.conn
                .execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")?;
        }
        Ok(())
    }

    /// 清空全部历史（含图片文件），返回删除的条数。
    pub fn clear(&mut self) -> Result<usize> {
        let transaction = self.conn.transaction()?;
        let removed = transaction
            .execute("DELETE FROM clips", [])
            .context(tr("清空剪贴板历史", "Couldn’t clear clipboard history"))?;
        transaction.execute("DELETE FROM skipped_copies", [])?;
        transaction.commit()?;
        // DELETE 只把页标成空闲，正文还原样留在文件里。清空是「这些我不想留了」：把库重写一遍。
        self.conn
            .execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")?;
        let entries = match fs::read_dir(&self.images_dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(removed),
            Err(err) => {
                return Err(err).with_context(|| {
                    trf!("读取 {}", "Couldn’t read {}", self.images_dir.display())
                });
            }
        };
        for entry in entries {
            let entry = entry
                .with_context(|| trf!("读取 {}", "Couldn’t read {}", self.images_dir.display()))?;
            remove_image(&entry.path())?;
        }
        Ok(removed)
    }

    /// 条数与占用的磁盘字节数（数据库 + WAL + 图片目录），给设置窗口显示。
    pub fn stats(&self, dir: &Path) -> Result<(usize, u64)> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM clips", [], |row| row.get(0))?;
        let mut bytes = 0;
        for name in [DB_FILE.to_string(), format!("{DB_FILE}-wal")] {
            bytes += fs::metadata(dir.join(name)).map_or(0, |m| m.len());
        }
        if let Ok(entries) = fs::read_dir(&self.images_dir) {
            for entry in entries.flatten() {
                bytes += entry.metadata().map_or(0, |m| m.len());
            }
        }
        Ok((usize::try_from(count).unwrap_or(0), bytes))
    }

    pub fn image_path(&self, entry: &Entry) -> PathBuf {
        self.images_dir.join(&entry.content)
    }

    fn write_image(&self, name: &str, bytes: &[u8]) -> Result<()> {
        let path = self.images_dir.join(name);
        if path.exists() {
            return Ok(());
        }
        // 先写临时文件再改名，避免进程中途退出留下半张图。
        let tmp = self.images_dir.join(format!("{name}.tmp"));
        fs::write(&tmp, bytes).with_context(|| {
            trf!(
                "写剪贴板图片 {}",
                "Couldn’t write clipboard image {}",
                tmp.display()
            )
        })?;
        fs::rename(&tmp, &path).with_context(|| {
            trf!(
                "保存剪贴板图片 {}",
                "Couldn’t save clipboard image {}",
                path.display()
            )
        })?;
        Ok(())
    }
}

/// 旧版本的库没有 `pinned` 列：补上（默认不置顶）。
fn add_pinned_column(conn: &Connection) -> Result<()> {
    let has_column = conn
        .prepare("SELECT 1 FROM pragma_table_info('clips') WHERE name = 'pinned'")?
        .exists([])?;
    if !has_column {
        conn.execute_batch("ALTER TABLE clips ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0")
            .context(tr(
                "给剪贴板数据库补置顶列",
                "Couldn’t add the pinned column to the clipboard database",
            ))?;
    }
    Ok(())
}

/// 删图片文件；文件已经不在（用户手动清过目录）不算错误，其他 IO 错误照常上报。
fn remove_image(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err).with_context(|| {
            trf!(
                "删除剪贴板图片 {}",
                "Couldn’t delete clipboard image {}",
                path.display()
            )
        }),
        _ => Ok(()),
    }
}

fn raw_entry(row: &Row<'_>) -> Result<Entry> {
    let kind: String = row.get(1)?;
    let chars: i64 = row.get(3)?;
    let source_name: Option<String> = row.get(6)?;
    let source_bundle: Option<String> = row.get(7)?;
    Ok(Entry {
        id: row.get(0)?,
        kind: Kind::parse(&kind)?,
        content: row.get(2)?,
        chars: usize::try_from(chars).unwrap_or(0),
        width: row.get(4)?,
        height: row.get(5)?,
        source: source_name.map(|name| Source {
            name,
            bundle_id: source_bundle,
        }),
        copied_at_ms: row.get(8)?,
        seq: row.get(9)?,
        pinned: row.get(10)?,
    })
}

fn digest(kind: Kind, bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(kind.as_str().as_bytes());
    hasher.update([0]);
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// 测试专用临时目录，析构时删除。
    pub(crate) struct TempDir(pub PathBuf);

    impl TempDir {
        pub(crate) fn new(tag: &str) -> Self {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "helmp-clipboard-{tag}-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn text(s: &str) -> NewClip {
        NewClip::Text(s.to_string())
    }

    #[test]
    fn duplicate_moves_to_front_and_keeps_id() {
        // 同一段文字反复复制是常态：若每次都新增一行，历史会被重复项淹没；
        // id 不变则面板上已经显示的结果在选中时仍然有效。
        let dir = TempDir::new("dup");
        let mut store = Store::open(&dir.0).unwrap();
        let (a, added_a) = store.add(text("alpha"), None, 1).unwrap();
        let (b, _) = store.add(text("beta"), None, 2).unwrap();
        assert_eq!(added_a, Added::New);

        let (again, added) = store.add(text("alpha"), None, 3).unwrap();
        assert_eq!(added, Added::Moved);
        assert_eq!(again.id, a.id);
        assert_eq!(again.copied_at_ms, 3);

        let order: Vec<i64> = store.load_all(100).unwrap().iter().map(|e| e.id).collect();
        assert_eq!(order, vec![a.id, b.id]);
    }

    #[test]
    fn duplicate_without_source_keeps_original_source() {
        // 启动时的补采集拿不到真实来源（此时前台是终端或启动器本身），不能覆盖掉原来记下的来源。
        let dir = TempDir::new("src");
        let mut store = Store::open(&dir.0).unwrap();
        let safari = Source {
            name: "Safari".into(),
            bundle_id: Some("com.apple.Safari".into()),
        };
        store.add(text("x"), Some(&safari), 1).unwrap();
        let (entry, _) = store.add(text("x"), None, 2).unwrap();
        assert_eq!(entry.source, Some(safari));
    }

    #[test]
    fn add_get_delete_round_trip() {
        let dir = TempDir::new("crud");
        let mut store = Store::open(&dir.0).unwrap();
        let (entry, _) = store.add(text("你好\n世界"), None, 10).unwrap();
        assert_eq!(entry.chars, 5);
        assert_eq!(store.get(entry.id).unwrap().unwrap().content, "你好\n世界");
        assert!(store.delete(entry.id).unwrap());
        assert!(store.get(entry.id).unwrap().is_none());
        assert!(!store.delete(entry.id).unwrap());
    }

    #[test]
    fn history_survives_reopen_and_seq_keeps_growing() {
        // 历史要跨重启保留；重开后新复制的内容必须排在旧内容前面。
        let dir = TempDir::new("reopen");
        let old_id = {
            let mut store = Store::open(&dir.0).unwrap();
            store.add(text("old"), None, 1).unwrap().0.id
        };
        let mut store = Store::open(&dir.0).unwrap();
        let (new, _) = store.add(text("new"), None, 2).unwrap();
        let order: Vec<i64> = store.load_all(100).unwrap().iter().map(|e| e.id).collect();
        assert_eq!(order, vec![new.id, old_id]);
    }

    #[test]
    fn load_all_truncates_preview_but_get_returns_full() {
        let dir = TempDir::new("preview");
        let mut store = Store::open(&dir.0).unwrap();
        let long = "长".repeat(50);
        let (entry, _) = store.add(NewClip::Text(long.clone()), None, 1).unwrap();
        let preview = store.load_all(10).unwrap().remove(0);
        assert_eq!(preview.content, "长".repeat(10));
        assert_eq!(preview.chars, 50);
        assert_eq!(store.get(entry.id).unwrap().unwrap().content, long);
    }

    fn image(bytes: &[u8]) -> NewClip {
        NewClip::Image {
            bytes: bytes.to_vec(),
            format: ImageFormat::Png,
            width: 1,
            height: 1,
        }
    }

    #[test]
    fn prune_removes_only_expired_entries_and_their_images() {
        // 「保留 N 天」是隐私承诺：过期内容（含图片文件）必须真的从磁盘消失，未过期的不能误删。
        let dir = TempDir::new("prune");
        let mut store = Store::open(&dir.0).unwrap();
        let (old, _) = store.add(text("old"), None, 1_000).unwrap();
        let (old_image, _) = store.add(image(b"img"), None, 1_500).unwrap();
        let image_file = store.image_path(&old_image);
        let (fresh, _) = store.add(text("fresh"), None, 5_000).unwrap();
        assert!(image_file.exists());

        let mut removed = store.prune_before(2_000).unwrap();
        removed.sort();
        assert_eq!(removed, vec![old.id, old_image.id]);
        assert!(!image_file.exists(), "过期图片文件必须删掉");
        let left: Vec<i64> = store.load_all(10).unwrap().iter().map(|e| e.id).collect();
        assert_eq!(left, vec![fresh.id]);
    }

    #[test]
    fn clear_wipes_rows_and_image_files() {
        // 设置里的「清空全部历史」：库和图片目录都要清干净，否则旧截图还躺在磁盘上。
        let dir = TempDir::new("clear");
        let mut store = Store::open(&dir.0).unwrap();
        store.add(text("a"), None, 1).unwrap();
        let (img, _) = store.add(image(b"img"), None, 2).unwrap();
        assert_eq!(store.stats(&dir.0).unwrap().0, 2);
        assert_eq!(store.clear().unwrap(), 2);
        assert!(store.load_all(10).unwrap().is_empty());
        assert!(!store.image_path(&img).exists());
        assert_eq!(store.stats(&dir.0).unwrap().0, 0);
    }

    #[test]
    fn clear_leaves_no_copied_text_in_the_database_files() {
        // 清空之后，复制过的密码、验证码不能还以明文躺在 sqlite 的空闲页或 WAL 里。
        let dir = TempDir::new("clear-disk");
        let mut store = Store::open(&dir.0).unwrap();
        let secret = "hunter2-correct-horse-battery-staple";
        store.add(text(secret), None, 1).unwrap();
        let on_disk = || {
            let mut bytes = Vec::new();
            for name in [DB_FILE.to_string(), format!("{DB_FILE}-wal")] {
                bytes.extend(fs::read(dir.0.join(name)).unwrap_or_default());
            }
            bytes.windows(secret.len()).any(|window| window == secret.as_bytes())
        };
        assert!(on_disk(), "写入后正文应当在库文件里，否则这个测试什么也没验");
        store.clear().unwrap();
        assert!(!on_disk());
    }

    #[test]
    fn pinned_entries_survive_retention_and_old_databases_migrate() {
        // 置顶就是「这条我要一直留着」：保留天数到期也不能删；老版本的库没有置顶列，打开时要补上而不是报错。
        let dir = TempDir::new("pin");
        {
            let conn = Connection::open(dir.0.join(DB_FILE)).unwrap();
            conn.execute_batch(
                "CREATE TABLE clips (id INTEGER PRIMARY KEY, kind TEXT NOT NULL, content TEXT NOT NULL,
                 hash TEXT NOT NULL UNIQUE, width INTEGER NOT NULL DEFAULT 0, height INTEGER NOT NULL DEFAULT 0,
                 source_name TEXT, source_bundle TEXT, copied_at INTEGER NOT NULL, seq INTEGER NOT NULL);
                 INSERT INTO clips (kind, content, hash, copied_at, seq) VALUES ('text', 'legacy', 'h1', 1, 1);",
            )
            .unwrap();
        }
        let mut store = Store::open(&dir.0).unwrap();
        let legacy = store.load_all(10).unwrap().remove(0);
        assert!(!legacy.pinned);
        let (old, _) = store.add(text("old"), None, 2).unwrap();
        assert!(store.set_pinned(old.id, true).unwrap().pinned);
        let removed = store.prune_before(1_000).unwrap();
        assert_eq!(removed, vec![legacy.id]);
        assert!(store.get(old.id).unwrap().is_some());
        assert!(!store.set_pinned(old.id, false).unwrap().pinned);
        assert!(store.set_pinned(9999, true).is_err());
    }

    #[test]
    fn budget_removes_oldest_payloads_and_keeps_recent_and_pinned_entries() {
        let dir = TempDir::new("budget");
        let mut store = Store::open(&dir.0).unwrap();
        let oldest = store.add(text("你好"), None, 1).unwrap().0;
        let old_image = store.add(image(b"1234"), None, 2).unwrap().0;
        let pinned = store.add(text("pinned"), None, 3).unwrap().0;
        store.set_pinned(pinned.id, true).unwrap();
        let recent = store.add(text("recent"), None, 4).unwrap().0;

        assert_eq!(store.prune_over_budget(4, 16).unwrap(), [oldest.id]);
        assert!(store.image_path(&old_image).is_file());
        assert_eq!(store.prune_over_budget(4, 8).unwrap(), [old_image.id]);
        assert!(!store.image_path(&old_image).exists());
        assert!(store.get(pinned.id).unwrap().is_some());
        assert!(store.get(recent.id).unwrap().is_some());
    }

    #[test]
    fn oversize_events_are_kept_separately_and_clearable() {
        let dir = TempDir::new("oversize-log");
        let mut store = Store::open(&dir.0).unwrap();
        store.log_oversize(1, "files", MAX_BYTES + 1).unwrap();
        store.log_oversize(2, "image", MAX_BYTES + 2).unwrap();
        store.prune_skip_log(2).unwrap();
        let logged: (i64, String, i64) = store
            .conn
            .query_row(
                "SELECT copied_at, kind, bytes FROM skipped_copies",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(logged, (2, "image".into(), MAX_BYTES as i64 + 2));
        assert!(store.load_all(10).unwrap().is_empty());
        assert_eq!(store.clear().unwrap(), 0);
        assert!(
            !store
                .conn
                .prepare("SELECT 1 FROM skipped_copies")
                .unwrap()
                .exists([])
                .unwrap()
        );
    }

    fn rich(text: &str, rtf: &[u8], html: &[u8]) -> NewClip {
        NewClip::RichText(
            text.into(),
            vec![
                Format {
                    uti: "public.html".into(),
                    data: html.to_vec(),
                },
                Format {
                    uti: "public.rtf".into(),
                    data: rtf.to_vec(),
                },
            ],
        )
    }

    fn format_count(store: &Store) -> i64 {
        store
            .conn
            .query_row("SELECT COUNT(*) FROM clip_formats", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn rich_formats_round_trip_but_list_and_dedupe_stay_plain_text() {
        // 回贴要拿回复制时的格式；列表、搜索看到的仍是纯文本，同样的字不因格式不同多出一条。
        let dir = TempDir::new("rich");
        let mut store = Store::open(&dir.0).unwrap();
        let (entry, _) = store
            .add(rich("Bold link", b"{\\rtf1 x}", b"<b>x</b>"), None, 1)
            .unwrap();
        assert_eq!(entry.content, "Bold link");
        let formats = store.formats(entry.id).unwrap();
        let utis: Vec<&str> = formats.iter().map(|f| f.uti.as_str()).collect();
        assert_eq!(
            utis,
            ["public.rtf", "public.html"],
            "按 RICH_TYPES 的优先级返回"
        );
        assert_eq!(formats[0].data, b"{\\rtf1 x}");
        assert_eq!(store.load_all(10).unwrap()[0].content, "Bold link");

        // 同样的字又从纯文本编辑器复制了一次：还是那一条，格式以最近这次为准（不再带格式）。
        let (again, added) = store.add(text("Bold link"), None, 2).unwrap();
        assert_eq!((again.id, added), (entry.id, Added::Moved));
        assert!(store.formats(entry.id).unwrap().is_empty());
        store.add(rich("Bold link", b"r2", b"h2"), None, 3).unwrap();
        assert_eq!(store.formats(entry.id).unwrap().len(), 2);
    }

    #[test]
    fn formats_go_away_with_their_entry() {
        // 删除、过期、清空都必须连富文本一起删：否则「删掉的内容」还以 RTF / HTML 躺在库里。
        let dir = TempDir::new("rich-delete");
        let mut store = Store::open(&dir.0).unwrap();
        let (a, _) = store.add(rich("a", b"r", b"h"), None, 1).unwrap();
        store.add(rich("b", b"r", b"h"), None, 5_000).unwrap();
        store.add(rich("c", b"r", b"h"), None, 6_000).unwrap();
        assert!(store.delete(a.id).unwrap());
        assert_eq!(format_count(&store), 4);
        store.prune_before(5_500).unwrap();
        assert_eq!(format_count(&store), 2);
        store.clear().unwrap();
        assert_eq!(format_count(&store), 0);
    }

    #[test]
    fn budget_counts_rich_formats() {
        // 富文本可能比纯文本大几十倍：不算进预算的话，历史库会悄悄涨过 50 MB 的上限。
        let dir = TempDir::new("rich-budget");
        let mut store = Store::open(&dir.0).unwrap();
        let old = store
            .add(rich("a", &[0; 100], &[0; 100]), None, 1)
            .unwrap()
            .0;
        let recent = store.add(text("b"), None, 4).unwrap().0;
        assert!(store.prune_over_budget(4, 202).unwrap().is_empty());
        assert_eq!(store.prune_over_budget(4, 100).unwrap(), [old.id]);
        assert!(store.get(recent.id).unwrap().is_some());
    }

    #[test]
    fn legacy_history_keeps_every_entry_as_plain_text() {
        // 升级前的历史一条都不能丢：打开旧库时补建格式表，旧条目照常列出、没有富文本、按纯文本写回；
        // 新复制的富文本照常记录。
        let dir = TempDir::new("rich-legacy");
        {
            let conn = Connection::open(dir.0.join(DB_FILE)).unwrap();
            conn.execute_batch(
                "CREATE TABLE clips (id INTEGER PRIMARY KEY, kind TEXT NOT NULL, content TEXT NOT NULL,
                 hash TEXT NOT NULL UNIQUE, width INTEGER NOT NULL DEFAULT 0, height INTEGER NOT NULL DEFAULT 0,
                 source_name TEXT, source_bundle TEXT, copied_at INTEGER NOT NULL, seq INTEGER NOT NULL,
                 pinned INTEGER NOT NULL DEFAULT 0);
                 INSERT INTO clips (kind, content, hash, copied_at, seq, pinned) VALUES ('text', 'legacy one', 'h1', 1, 1, 1);
                 INSERT INTO clips (kind, content, hash, copied_at, seq) VALUES ('text', 'legacy two', 'h2', 2, 2);",
            )
            .unwrap();
        }
        let mut store = Store::open(&dir.0).unwrap();
        let legacy: Vec<(String, bool)> = store
            .load_all(100)
            .unwrap()
            .into_iter()
            .map(|e| (e.content, e.pinned))
            .collect();
        assert_eq!(
            legacy,
            [("legacy two".into(), false), ("legacy one".into(), true)]
        );
        assert!(store.formats(1).unwrap().is_empty());
        let (new, _) = store.add(rich("new", b"r", b"h"), None, 3).unwrap();
        assert_eq!(store.formats(new.id).unwrap().len(), 2);
        drop(store);
        // 再开一次（已迁移过的库）不报错，内容不变。
        let store = Store::open(&dir.0).unwrap();
        assert_eq!(store.load_all(100).unwrap().len(), 3);
        assert_eq!(store.formats(new.id).unwrap().len(), 2);
    }

    #[test]
    fn touch_moves_to_front() {
        let dir = TempDir::new("touch");
        let mut store = Store::open(&dir.0).unwrap();
        let (a, _) = store.add(text("a"), None, 1).unwrap();
        store.add(text("b"), None, 2).unwrap();
        store.touch(a.id, 3).unwrap();
        assert_eq!(store.load_all(10).unwrap()[0].id, a.id);
        assert!(store.touch(9999, 4).is_err());
    }
}
