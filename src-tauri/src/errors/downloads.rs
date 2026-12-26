//! What the download queue can refuse.

pub(crate) const ALREADY_RETRIED: &str = "此任务已经重试过，请在新的任务上操作";
pub(crate) const HISTORY_CHANGED: &str = "Download history changed";
pub(crate) const BUSY: &str = "有任务正在下载或排队，请等待完成后再清理";
