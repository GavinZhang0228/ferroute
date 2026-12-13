use rusqlite::ErrorCode;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("数据库出错: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("读写文件出错: {0}")]
    Io(#[from] std::io::Error),
    /// 要找的东西不存在，比如用户、令牌、渠道
    #[error("{0}")]
    NotFound(String),
    /// 名字重复之类的冲突
    #[error("{0}")]
    Conflict(String),
    /// 输入不合法
    #[error("{0}")]
    Invalid(String),
    /// 加密、解密出错
    #[error("{0}")]
    Crypto(String),
    #[error("{0}")]
    Internal(String),
}

pub type Result<T, E = StoreError> = std::result::Result<T, E>;

impl StoreError {
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid(message.into())
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::NotFound(message.into())
    }
}

/// 违反了唯一约束（名字重复）。
pub(crate) fn is_unique_violation(error: &rusqlite::Error) -> bool {
    matches!(error, rusqlite::Error::SqliteFailure(e, _)
    if e.code == ErrorCode::ConstraintViolation
        && matches!(
            e.extended_code.get(),
            rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE | rusqlite::ffi::SQLITE_CONSTRAINT_PRIMARYKEY
        ))
}

/// 把唯一约束冲突换成给人看的提示，其余错误原样返回。
pub(crate) fn conflict_as(message: impl Into<String>) -> impl FnOnce(rusqlite::Error) -> StoreError {
    let message = message.into();
    move |error| if is_unique_violation(&error) { StoreError::Conflict(message) } else { error.into() }
}
