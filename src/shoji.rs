//! Bounded Shoji directory snapshot. Bytes and mutations use manager_document.
use crate::{store::Docs, Error, Result};
use miniframework::Request;
use shoji_model::{Action, Disk, Reply, Row, View, PAGE, VERSION};
use std::collections::BTreeMap;

pub fn directory(req: &Request<'_>, user: &str, quota: u64, docs: Option<&Docs>) -> Result<Reply> {
    let path = req.param("path").unwrap_or_default();
    let filter = req.param("filter").unwrap_or_default();
    if path.len() > 4096
        || (!path.is_empty()
            && path
                .split('/')
                .any(|s| matches!(s, "" | "." | "..") || s.contains('\0')))
        || filter.len() > 256
    {
        return Err(Error::new(400, "Invalid directory or filter"));
    }
    let page = req
        .param("page")
        .as_deref()
        .unwrap_or("0")
        .parse::<usize>()
        .map_err(|_| Error::new(400, "Invalid page"))?;
    let mut breadcrumbs = vec![user.to_owned()];
    let prefix = if path.is_empty() {
        String::new()
    } else {
        breadcrumbs.extend(path.split('/').map(str::to_owned));
        format!("{path}/")
    };
    let mut used = 0;
    let mut entries = BTreeMap::new();
    let needle = filter.to_lowercase();
    for (key, doc) in docs.into_iter().flat_map(|d| d.iter()) {
        used += doc.length;
        if let Some(tail) = key.strip_prefix(&prefix) {
            let (name, folder) = tail
                .split_once('/')
                .map_or((tail, false), |(name, _)| (name, true));
            if needle.is_empty() || name.to_lowercase().contains(&needle) {
                entries.insert((!folder, name), doc);
            }
        }
    }
    let total = entries.len();
    let page = page.min(total.saturating_sub(1) / PAGE);
    let rows = entries
        .into_iter()
        .skip(page * PAGE)
        .take(PAGE)
        .map(|((file, name), d)| Row {
            name: name.to_owned(),
            folder: !file,
            bytes: if file { d.length } else { 0 },
            modified: if file { d.modified } else { 0 },
            revision: if file {
                d.version.clone()
            } else {
                String::new()
            },
        })
        .collect();
    let actions = [
        ("Folder", "upload", "Import", "upload"),
        ("Item", "open", "Open", "item"),
        ("Item", "download", "Export", "file"),
        ("Item", "delete", "Delete", "confirm"),
        ("Drive", "refresh", "Refresh", ""),
        ("Drive", "logout", "Sign out", ""),
    ]
    .into_iter()
    .map(|(group, op, label, input)| Action {
        group: group.into(),
        op: op.into(),
        label: label.into(),
        input: input.into(),
        enabled: true,
    })
    .collect();
    Ok(Reply::View(Box::new(View {
        version: VERSION,
        title: format!("Documents  •  {user}"),
        path: breadcrumbs.join(" / "),
        breadcrumbs,
        rows,
        actions,
        disk: Disk {
            mounted: true,
            capacity: quota,
            free: quota.saturating_sub(used),
            on_device: cfg!(target_os = "espidf"),
            scan: format!("{} documents in account", docs.map_or(0, |d| d.len())),
            ..Default::default()
        },
        page,
        total,
        filter: filter.into_owned(),
        status: "Ready".into(),
        trash: false,
        clipboard: String::new(),
    })))
}
