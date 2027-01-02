//! Private interface between the code generator and the generated program's runtime.

pub mod format;
pub mod library;
pub mod numeric;
pub mod standard;
pub mod storage;

macro_rules! operations {
    ($($op:ident),+ $(,)?) => {
        #[repr(i64)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Operation { $($op),+ }

        impl Operation {
            pub fn from_word(value: i64) -> Option<Self> {
                const ALL: &[Operation] = &[ $(Operation::$op),+ ];
                ALL.get(usize::try_from(value).ok()?).copied()
            }
        }
    }
}

operations! {
    ArrayLiteral,
    ArrayFill,
    Get,
    CheckIndex,
    Set,
    Append,
    Remove,
    Len,
    Dimension,
    Snapshot,
    TextLiteral,
    BytesLiteral,
    Concat,
    TextEqual,
    TextNotEqual,
    TextLen,
    CharAt,
    Substr,
    Encode,
    Decode,
    Slice,
    ByteCast,
    PrintValues,
    DictLiteral,
    SetLiteral,
    Contains,
    DictRemove,
    Keys,
    Values,
    SetAdd,
    Union,
    Intersection,
    StructLiteral,
    CopyStruct,
    GetField,
    BorrowField,
    SetField,
    BorrowElement,
    OptionalSome,
    OptionalValue,
    OptionalEqual,
    OptionalNotEqual,
    DictGet,
    ExceptionNew,
    SystemExit,
    SystemOs,
    SystemMonotonic,
    SystemRun,
    EnvGet,
    EnvSet,
    EnvUnset,
    EnvArgs,
    PathJoin,
    PathBasename,
    PathDirname,
    PathExtension,
    PathIsAbsolute,
    FilesReadText,
    FilesWriteText,
    FilesReadBytes,
    FilesWriteBytes,
    FilesOpen,
    FilesClose,
    FilesRead,
    FilesWrite,
    FilesExists,
    FilesIsDir,
    FilesListDir,
    FilesCreateDir,
    TcpConnect,
    TcpRead,
    TcpWrite,
    TcpClose,
    TcpListen,
    TcpAccept,
    TcpLocalPort,
    UdpBind,
    UdpLocalPort,
    UdpSend,
    UdpRecv,
    UdpClose,
    Input,
    ReadLine,
    IntToFloat,
    Numeric,
    FloatNegate,
    BitNot,
    IntCast,
    FloatCast,
    BoolCast,
    StrCast,
    MathFloor,
    MathCeil,
    MathRound,
    MathAbsInt,
    MathAbsFloat,
    MathSqrt,
    MathSin,
    MathCos,
    MathTan,
    RandomSeed,
    RandomInt,
    RandomFloat,
    RegexIsMatch,
    RegexFind,
    JsonParse,
    JsonStringify,
    JsonNull,
    JsonBool,
    JsonInt,
    JsonFloat,
    JsonString,
    JsonArray,
    JsonObject,
    JsonAsInt,
    JsonAsFloat,
    JsonAsString,
    JsonAsBool,
    JsonGetIndex,
    JsonGetKey,
    JsonSetIndex,
    JsonSetKey,
    JsonAppend,
    DateToday,
    DateNow,
    DateConstruct,
    TimeConstruct,
    DateTimeLocal,
    DateTimeUtc,
    DateFormat,
    DateFormatUtc,
    DurationDays,
    DurationHours,
    DurationSeconds,
    DurationTotal,
    DateAddDuration,
    DateSubtractDuration,
    DateDifference,
    DurationAdd,
    DurationSubtract,
    HttpOptions,
    HttpGet,
    HttpDelete,
    HttpPost,
    HttpPut,
    HttpPatch,
    Format,
    AssertFailure,
    AssertEqualFailure,
    AssertThrowsFailure,
    StreamBegin,
    StreamNext,
    StreamClose,
    IsClosed,
    Copy,
    BytesGet,
    BytesSet,
    ArrayGet,
    ArrayCheckIndex,
    ArraySet,
    RegexCompile,
    ArrayUpdate,
    StreamPoll,
    DateFromInstant,
    DateTimeInZone,
    DateFormatInZone,
    JsonKindOf,
    JsonArrayLen,
    JsonFieldOrNull,
    DateParseRfc3339,
    DateFormatRfc3339,
    GcCollect,
    GcPending,
    TextSplit,
    TextJoin,
    TextTrim,
    TextReplace,
    TextFind,
    TextStartsWith,
    TextEndsWith,
    TextUpper,
    TextLower,
    FilesReadLine,
    FilesLines,
    FilesSize,
    FilesCopy,
    FilesRename,
    FilesRemove,
    ArraySortWord,
    ArraySortFloat,
    ArraySortText,
    ArrayReverse,
    ArrayContainsWord,
    ArrayContainsFloat,
    ArrayContainsWordAsFloat,
    ArrayContainsText,
    ArrayContainsOptional,
    ArrayContainsOptionalFloat,
    MathLog,
    MathLog10,
    MathExp,
    MathPow,
    MathAtan2,
    MathMinInt,
    MathMinFloat,
    MathMaxInt,
    MathMaxFloat,
    MathClampInt,
    MathClampFloat,
    RegexFindAll,
    RegexReplace,
    RegexSplit,
    SystemSleep,
    Base64Encode,
    Base64Decode,
    UrlParse,
    UrlEscape,
    UrlUnescape,
    ThreadSpawn,
    ThreadComplete,
    ThreadJoin,
    ThreadChannel,
    ThreadTakeSender,
    ThreadTakeReceiver,
    ThreadSend,
    ThreadReceive,
    ThreadClose,
    ThreadCount,
    ThreadState,
    // Reserved compatibility operations from the pre-unification TCP ABI.
    TcpShare,
    TcpSharedRead,
    TcpSharedWrite,
    TcpSharedClose,
    TcpSharedIsClosed,
    TcpAcceptTimeout,
}

/// Private boundary used by the typed JSON helpers, not an XBN type descriptor.
#[repr(i64)]
#[derive(Clone, Copy)]
pub enum JsonKind {
    Null,
    Bool,
    Int,
    Float,
    Text,
    Array,
    Object,
}

pub const JSON_MAX_DEPTH: usize = 128;

pub const PRINT_INT: i64 = 0;
pub const PRINT_BOOL: i64 = 1;
pub const PRINT_TEXT: i64 = 2;
pub const PRINT_NULL: i64 = 3;
pub const PRINT_FLOAT: i64 = 4;
pub const PRINT_ARRAY: i64 = 5;
pub const PRINT_DEBUG: i64 = 6;
pub const PRINT_OPTIONAL: i64 = 8;

pub const ADD_OVERFLOW: i32 = 1;
pub const INDEX_ERROR: i32 = 5;
pub const VALUE_ERROR: i32 = 6;
pub const SIZE_OVERFLOW: i32 = 7;
pub const KEY_ERROR: i32 = 8;

// Resume and StreamPoll return -1 with an owned value, 0 at end, or an error.
pub const STREAM_YIELDED: i32 = -1;
pub const EXCEPTION_SIGNAL: i32 = 9;
pub const EXIT_SIGNAL: i32 = 10;
pub const FILE_ERROR: i32 = 11;
pub const PROCESS_ERROR: i32 = 12;
pub const NETWORK_ERROR: i32 = 13;
pub const EOF_ERROR: i32 = 14;
pub const ZERO_DIVISION: i32 = 15;
pub const INTEGER_OVERFLOW: i32 = 16;
pub const STREAM_ACTIVE: i32 = 17;
pub const TIMEOUT_ERROR: i32 = 18;
pub const RESOURCE_LIMIT_ERROR: i32 = 19;
pub const STDIN_BUSY_ERROR: i32 = 20;
pub const TCP_DIRECTION_BUSY_ERROR: i32 = 21;
pub const THREAD_MAX_THREADS: usize = 64;

#[repr(i64)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExceptionKind {
    Error = 1,
    FileError,
    NetworkError,
    ProcessError,
    ValueError,
    IndexError,
    KeyError,
    ZeroDivisionError,
    OverflowError,
    EOFError,
    AssertionError,
    TimeoutError,
    ResourceLimitError,
}

impl ExceptionKind {
    pub const ALL: [Self; 13] = [
        Self::Error,
        Self::FileError,
        Self::NetworkError,
        Self::ProcessError,
        Self::ValueError,
        Self::IndexError,
        Self::KeyError,
        Self::ZeroDivisionError,
        Self::OverflowError,
        Self::EOFError,
        Self::AssertionError,
        Self::TimeoutError,
        Self::ResourceLimitError,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Error => "Error",
            Self::FileError => "FileError",
            Self::NetworkError => "NetworkError",
            Self::ProcessError => "ProcessError",
            Self::ValueError => "ValueError",
            Self::IndexError => "IndexError",
            Self::KeyError => "KeyError",
            Self::ZeroDivisionError => "ZeroDivisionError",
            Self::OverflowError => "OverflowError",
            Self::EOFError => "EOFError",
            Self::AssertionError => "AssertionError",
            Self::TimeoutError => "TimeoutError",
            Self::ResourceLimitError => "ResourceLimitError",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

impl Operation {
    pub fn runtime_symbol(self) -> &'static str {
        use Operation::*;
        match self {
            ThreadSpawn | ThreadComplete | ThreadJoin | ThreadChannel | ThreadTakeSender
            | ThreadTakeReceiver | ThreadSend | ThreadReceive | ThreadClose | ThreadCount | ThreadState => "xb_thread_op",
            TcpRead | TcpWrite | TcpShare | TcpSharedRead | TcpSharedWrite | TcpSharedClose
            | TcpSharedIsClosed => "xb_shared_tcp_op",
            TcpAcceptTimeout => "xb_tcp_accept_timeout",
            GcCollect | GcPending => "xb_gc_op",
            EnvGet | EnvSet | EnvUnset | EnvArgs => "xb_env_op",
            SystemOs | SystemMonotonic | SystemRun => "xb_system_op",
            SystemSleep => "xb_system_sleep",
            Base64Encode | Base64Decode => "xb_base64_op",
            UrlParse | UrlEscape | UrlUnescape => "xb_url_op",
            PathJoin | PathBasename | PathDirname | PathExtension | PathIsAbsolute => "xb_path_op",
            FilesOpen | FilesClose | FilesRead | FilesWrite | FilesReadText | FilesWriteText
            | FilesReadBytes | FilesWriteBytes | FilesExists | FilesIsDir | FilesListDir
            | FilesCreateDir | FilesReadLine | FilesLines | FilesSize | FilesCopy | FilesRename
            | FilesRemove => "xb_files_op",
            TcpConnect | TcpClose | TcpListen | TcpAccept | TcpLocalPort
            | UdpBind | UdpLocalPort | UdpSend | UdpRecv | UdpClose => "xb_net_op",
            Input | ReadLine => "xb_console_op",
            IntToFloat | Numeric | FloatNegate | BitNot | IntCast | FloatCast | BoolCast
            | StrCast | MathFloor | MathCeil | MathRound | MathAbsInt | MathAbsFloat | MathSqrt
            | MathSin | MathCos | MathTan => "xb_numeric_op",
            MathLog | MathLog10 | MathExp | MathPow | MathAtan2 | MathMinInt | MathMinFloat
            | MathMaxInt | MathMaxFloat | MathClampInt | MathClampFloat => "xb_math_op",
            RandomSeed | RandomInt | RandomFloat => "xb_random_op",
            TextSplit | TextJoin | TextTrim | TextReplace | TextFind | TextStartsWith
            | TextEndsWith | TextUpper | TextLower => "xb_string_op",
            RegexIsMatch | RegexFind | RegexCompile | RegexFindAll | RegexReplace | RegexSplit => {
                "xb_regex_op"
            }
            JsonParse | JsonStringify | JsonNull | JsonBool | JsonInt | JsonFloat | JsonString
            | JsonArray | JsonObject | JsonAsInt | JsonAsFloat | JsonAsString | JsonAsBool
            | JsonGetIndex | JsonGetKey | JsonSetIndex | JsonSetKey | JsonAppend | JsonKindOf
            | JsonArrayLen | JsonFieldOrNull => "xb_json_op",
            DateToday | DateNow | DateConstruct | TimeConstruct | DateTimeLocal | DateTimeUtc
            | DateFormat | DateFormatUtc | DateFromInstant | DateTimeInZone | DateFormatInZone
            | DateParseRfc3339 | DateFormatRfc3339 | DurationDays | DurationHours
            | DurationSeconds | DurationTotal | DateAddDuration | DateSubtractDuration
            | DateDifference | DurationAdd | DurationSubtract => "xb_datetime_op",
            HttpOptions | HttpGet | HttpDelete | HttpPost | HttpPut | HttpPatch => "xb_http_op",
            Format => "xb_format_op",
            AssertFailure | AssertEqualFailure | AssertThrowsFailure => "xb_test_op",
            StreamBegin | StreamNext | StreamClose | StreamPoll => "xb_stream_op",
            Len => "xb_collection_len",
            BytesGet => "xb_bytes_get",
            BytesSet => "xb_bytes_set",
            ArrayGet => "xb_array_get",
            ArrayCheckIndex => "xb_array_check_index",
            ArraySet => "xb_array_set",
            ArrayUpdate => "xb_array_update",
            _ => "xb_collection_op",
        }
    }
}

#[cfg(test)]
mod tcp_abi_tests {
    use super::{
        Operation,
        standard::{Module, PublicType},
    };

    #[test]
    fn tcp_public_api_reuses_old_operation_ids_and_reserves_legacy_ids() {
        use Operation::*;
        for (id, op, symbol) in [
            (69, TcpConnect, "xb_net_op"),
            (70, TcpRead, "xb_shared_tcp_op"),
            (71, TcpWrite, "xb_shared_tcp_op"),
            (72, TcpClose, "xb_net_op"),
            (73, TcpListen, "xb_net_op"),
            (74, TcpAccept, "xb_net_op"),
            (75, TcpLocalPort, "xb_net_op"),
            (153, IsClosed, "xb_collection_op"),
            (229, TcpShare, "xb_shared_tcp_op"),
            (230, TcpSharedRead, "xb_shared_tcp_op"),
            (231, TcpSharedWrite, "xb_shared_tcp_op"),
            (232, TcpSharedClose, "xb_shared_tcp_op"),
            (233, TcpSharedIsClosed, "xb_shared_tcp_op"),
            (234, TcpAcceptTimeout, "xb_tcp_accept_timeout"),
        ] {
            assert_eq!(Operation::from_word(id), Some(op));
            assert_eq!(op as i64, id);
            assert_eq!(op.runtime_symbol(), symbol);
        }
        assert_eq!(
            PublicType::named(Module::Net, "TcpStream"),
            Some(PublicType::TcpStream)
        );
        assert!(PublicType::named(Module::Net, "SharedTcpStream").is_none());
        assert!(Module::Net.functions("tcp_share").next().is_none());
        assert_eq!(Module::Net.functions("tcp_read").count(), 1);
        assert_eq!(Module::Net.functions("tcp_write").count(), 1);
    }
}
