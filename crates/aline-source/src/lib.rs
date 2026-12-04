//! 文件字节与存储元数据的受检边界，独立于文档缓冲。

mod atomic;
mod baseline;
mod decode;
mod encode;
pub mod fs;
mod storage;

pub use atomic::{
    AtomicFailure, AtomicFailureKind, AtomicStage, BaselineError, Cancellation, ExclusiveMoveError,
    ExclusiveMoveOutcome, ExistingTarget, ExistingTargetKind, InvalidInput, IoBudget,
    MoveObservation, PreparedAtomic, PreparedReplacement, PublishedMove, ReplacementCleanup,
    ReplacementDurability, ReplacementReceipt, UnverifiedMove, Written, prepare_atomic,
    prepare_checked_replace, publish_exclusive_move,
};
pub use baseline::SourceBaseline;
pub use decode::{DecodeError, DecodedSource, LineEnding, StorageMetadata, decode};
pub use encode::{EncodeError, EncodedBytes, encode};
pub use storage::{
    BaselineId, DiskVersion, StorageBudget, StorageError, StorageRange, StorageSnapshot,
};
