//! File search through the Windows Search index (the same index Start and File Explorer use).
//!
//! Queries go to the indexer's OLE DB provider with Windows Search SQL, as Microsoft documents:
//! `IDataInitialize::GetDataSource` with the provider's connection string, then
//! `IDBInitialize`, `IDBCreateSession`, `IDBCreateCommand`, `ICommandText` and an `IRowset`
//! read through an `IAccessor` binding. Nothing is crawled here: only what the indexer already
//! holds is returned, so a query takes milliseconds and never touches the disk.
//!
//! Microsoft Learn:
//! - <https://learn.microsoft.com/en-us/windows/win32/search/-search-sql-windowssearch-entry>
//! - <https://learn.microsoft.com/en-us/windows/win32/search/-search-3x-wds-qryidx-overview>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/msdasc/nf-msdasc-idatainitialize-getdatasource>
//! - <https://learn.microsoft.com/en-us/previous-versions/windows/desktop/ms709827(v=vs.85)> (IRowset)
//!
//! Needs a COM apartment on the calling thread; run it on a worker thread.

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Search::{
    DB_S_ENDOFROWSET, DBACCESSOR_ROWDATA, DBBINDING, DBMEMOWNER_CLIENTOWNED, DBPARAMIO_NOTPARAM,
    DBPART_LENGTH, DBPART_STATUS, DBPART_VALUE, DBSTATUS_S_OK, DBTYPE_WSTR, HACCESSOR, IAccessor,
    ICommand, ICommandText, IDBCreateCommand, IDBCreateSession, IDBInitialize, IDataInitialize,
    IRowset, MSDAINITIALIZE,
};
use windows::core::{GUID, IUnknown, Interface, PCWSTR};

/// `DBGUID_DEFAULT` from the Windows SDK's `oledb.h` (not in the `windows` crate): the
/// provider's default command dialect, which for the indexer is Windows Search SQL.
const DBGUID_DEFAULT: GUID = GUID::from_u128(0xc8b521fb_5cf3_11ce_ade5_00aa0044773d);

/// The indexer's connection string, as `ISearchQueryHelper::get_ConnectionString` returns it.
const CONNECTION: &str = "Provider=Search.CollatorDSO;Extended Properties='Application=Windows';";

/// Longest value read per column, in UTF-16 units; longer paths come back truncated and are
/// skipped.
const MAX_CHARS: usize = 1024;
const COLUMNS: usize = 3;

/// One indexed file or folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    /// Full path, as shown to users (`System.ItemPathDisplay`).
    pub path: String,
    /// The file name with its extension (`System.FileName`).
    pub name: String,
    pub folder: bool,
}

/// An open session with the indexer. Keep it for many queries on the same thread.
pub struct Index {
    commands: IDBCreateCommand,
}

/// One column's slot in the row buffer: status, length in bytes, then the value.
#[repr(C)]
struct Cell {
    status: u32,
    length: usize,
    value: [u16; MAX_CHARS],
}

#[repr(C)]
struct Row {
    cells: [Cell; COLUMNS],
}

impl Index {
    /// Connects to the indexer. Fails when the Windows Search service is off or missing,
    /// which callers should show as "unavailable", not as "no results".
    pub fn open() -> crate::Result<Self> {
        let conn = crate::wide(CONNECTION);
        // SAFETY: COM is initialized on this thread (documented requirement). The connection
        // string outlives the call; every interface is released on drop.
        unsafe {
            let init: IDataInitialize =
                CoCreateInstance(&MSDAINITIALIZE, None, CLSCTX_INPROC_SERVER)?;
            let mut source: Option<IUnknown> = None;
            init.GetDataSource(
                None,
                CLSCTX_INPROC_SERVER.0,
                PCWSTR(conn.as_ptr()),
                &IDBInitialize::IID,
                &mut source,
            )?;
            let source: IDBInitialize = source.ok_or_else(crate::Error::empty)?.cast()?;
            source.Initialize()?;
            let sessions: IDBCreateSession = source.cast()?;
            let session = sessions.CreateSession(None, &IDBCreateCommand::IID)?;
            Ok(Self {
                commands: session.cast()?,
            })
        }
    }

    /// Files and folders whose names contain words starting with every word of `query`, best
    /// ranked first, at most `max`. Only the user's indexed locations are searched.
    pub fn search(&self, query: &str, max: usize) -> crate::Result<Vec<Hit>> {
        let Some(sql) = sql(query, max) else {
            return Ok(Vec::new());
        };
        self.run(&sql, max)
    }

    fn run(&self, sql: &str, max: usize) -> crate::Result<Vec<Hit>> {
        let sql = crate::wide(sql);
        // SAFETY: COM objects are used on the thread that created them and released on drop.
        // The SQL text outlives `SetCommandText`. The row buffer is a `Row`, whose layout the
        // bindings below describe exactly (offsets from `offset_of!`, value sizes in bytes),
        // and it outlives every `GetData`. Row handles come from `GetNextRows` into an array
        // we own and are released once each.
        unsafe {
            let command: ICommandText = self
                .commands
                .CreateCommand(None, &ICommandText::IID)?
                .cast()?;
            command.SetCommandText(&DBGUID_DEFAULT, PCWSTR(sql.as_ptr()))?;
            let command: ICommand = command.cast()?;
            let mut rows: Option<IUnknown> = None;
            command.Execute(None, &IRowset::IID, None, None, Some(&mut rows))?;
            let rowset: IRowset = rows.ok_or_else(crate::Error::empty)?.cast()?;
            let accessor: IAccessor = rowset.cast()?;

            let bindings: Vec<DBBINDING> = (0..COLUMNS)
                .map(|i| {
                    let base = core::mem::offset_of!(Row, cells) + i * size_of::<Cell>();
                    DBBINDING {
                        iOrdinal: i + 1,
                        obValue: base + core::mem::offset_of!(Cell, value),
                        obLength: base + core::mem::offset_of!(Cell, length),
                        obStatus: base + core::mem::offset_of!(Cell, status),
                        dwPart: (DBPART_VALUE.0 | DBPART_LENGTH.0 | DBPART_STATUS.0) as u32,
                        dwMemOwner: DBMEMOWNER_CLIENTOWNED.0 as u32,
                        eParamIO: DBPARAMIO_NOTPARAM.0 as u32,
                        cbMaxLen: MAX_CHARS * 2,
                        wType: DBTYPE_WSTR.0 as u16,
                        ..Default::default()
                    }
                })
                .collect();
            let mut handle = HACCESSOR::default();
            accessor.CreateAccessor(
                DBACCESSOR_ROWDATA.0 as u32,
                bindings.len(),
                bindings.as_ptr(),
                size_of::<Row>(),
                &mut handle,
                None,
            )?;

            let mut hits = Vec::new();
            let mut row: Box<Row> = Box::new(core::mem::zeroed());
            let mut handles = [0usize; 32];
            let result = loop {
                let mut got = 0usize;
                let mut array = handles.as_mut_ptr();
                // Called through the vtable: the crate's wrapper takes the row-handle array
                // as a slice of pointers, which does not match the documented signature
                // (`HROW**` pointing at a caller-provided array of `cRows` handles).
                let hr = (Interface::vtable(&rowset).GetNextRows)(
                    rowset.as_raw(),
                    0,
                    0,
                    handles.len() as isize,
                    &mut got,
                    &mut array,
                );
                if hr.is_err() {
                    break Err(hr.into());
                }
                for &h in &handles[..got] {
                    if rowset
                        .GetData(h, handle, (&mut *row as *mut Row).cast())
                        .is_ok()
                        && let Some(hit) = read_row(&row)
                    {
                        hits.push(hit);
                    }
                }
                if got > 0 {
                    let _ = rowset.ReleaseRows(
                        got,
                        handles.as_ptr(),
                        core::ptr::null(),
                        core::ptr::null_mut(),
                        core::ptr::null_mut(),
                    );
                }
                if hr == DB_S_ENDOFROWSET || got == 0 || hits.len() >= max {
                    break Ok(());
                }
            };
            let _ = accessor.ReleaseAccessor(handle, None);
            result.map(|()| hits)
        }
    }
}

/// A cell's text, or `None` when it is null, truncated or empty.
fn cell_text(c: &Cell) -> Option<String> {
    if c.status != DBSTATUS_S_OK.0 as u32 {
        return None;
    }
    let n = (c.length / 2).min(MAX_CHARS);
    let s = String::from_utf16_lossy(&c.value[..n]);
    (!s.is_empty()).then_some(s)
}

fn read_row(row: &Row) -> Option<Hit> {
    let path = cell_text(&row.cells[0])?;
    let name = cell_text(&row.cells[1]).unwrap_or_else(|| {
        path.rsplit('\\')
            .next()
            .unwrap_or(path.as_str())
            .to_string()
    });
    // System.ItemType is "Directory" for folders and the extension for files.
    let folder = cell_text(&row.cells[2]).is_some_and(|t| t.eq_ignore_ascii_case("directory"));
    Some(Hit { path, name, folder })
}

/// Words of a user query, safe inside a Windows Search `CONTAINS` phrase: quotes, wildcards
/// and operators are dropped (they would change the query's meaning or break it).
fn words(query: &str) -> Vec<String> {
    query
        .split(|c: char| c.is_whitespace() || "\"'*()[]{}<>!=&|,;:\\/".contains(c))
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// The Windows Search SQL for `query`, or `None` when it has no searchable words. Every word
/// must begin a word of the file name (`"word*"` is a prefix term); results come from the
/// user's indexed locations (`SCOPE='file:'`), best ranked first.
fn sql(query: &str, max: usize) -> Option<String> {
    let terms: Vec<String> = words(query).iter().map(|w| format!("\"{w}*\"")).collect();
    if terms.is_empty() {
        return None;
    }
    Some(format!(
        "SELECT TOP {max} System.ItemPathDisplay, System.FileName, System.ItemType \
         FROM SystemIndex WHERE SCOPE='file:' AND CONTAINS(System.FileName, '{}') \
         ORDER BY System.Search.Rank DESC",
        terms.join(" AND ")
    ))
}

#[cfg(test)]
mod tests {
    use super::{sql, words};

    #[test]
    fn query_words_drop_operators_and_quotes() {
        assert_eq!(words("  tax 'report\" 2024* "), ["tax", "report", "2024"]);
        assert_eq!(words("a(b)c"), ["a", "b", "c"]);
        assert!(words(" * \" ").is_empty());
    }

    #[test]
    fn sql_uses_prefix_terms() {
        let s = sql("tax report", 20).unwrap();
        assert!(s.starts_with("SELECT TOP 20 "), "{s}");
        assert!(
            s.contains("CONTAINS(System.FileName, '\"tax*\" AND \"report*\"')"),
            "{s}"
        );
        assert!(sql("**", 20).is_none());
    }

    /// Queries the real index (machine dependent): `cargo test -p crow-win32 -- --ignored`.
    #[test]
    #[ignore]
    fn searches_the_index() {
        let _com = crate::com::init_sta().unwrap();
        let t = std::time::Instant::now();
        let index = super::Index::open().unwrap();
        let opened = t.elapsed();
        if let Ok(q) = std::env::var("CROW_SQL") {
            println!("{:?}", index.run(&q, 20).map(|v| v.len()));
            return;
        }
        for q in ["read", "desk", "cargo"] {
            let t = std::time::Instant::now();
            let hits = index.search(q, 20).unwrap();
            println!(
                "{q}: {} hits in {:?} (open {opened:?})",
                hits.len(),
                t.elapsed()
            );
            for h in hits.iter().take(5) {
                println!("  {}{}", h.path, if h.folder { " [folder]" } else { "" });
            }
        }
    }
}
