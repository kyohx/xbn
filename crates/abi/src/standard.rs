//! Public names and signatures of standard modules, shared by the compiler and runtime.
use crate::Operation;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Module {
    System,
    Path,
    Files,
    Env,
    Net,
    Math,
    Random,
    Regex,
    String,
    Json,
    Datetime,
    Http,
    Test,
    Gc,
    Base64,
    Url,
    Thread,
}

impl Module {
    pub const ALL: &[Self] = &[
        Self::System,
        Self::Path,
        Self::Files,
        Self::Env,
        Self::Net,
        Self::Math,
        Self::Random,
        Self::Regex,
        Self::String,
        Self::Json,
        Self::Datetime,
        Self::Http,
        Self::Test,
        Self::Gc,
        Self::Base64,
        Self::Url,
        Self::Thread,
    ];

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|module| module.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Path => "path",
            Self::Files => "files",
            Self::Env => "env",
            Self::Net => "net",
            Self::Math => "math",
            Self::Random => "random",
            Self::Regex => "regex",
            Self::String => "string",
            Self::Json => "json",
            Self::Datetime => "datetime",
            Self::Http => "http",
            Self::Test => "test",
            Self::Gc => "gc",
            Self::Base64 => "base64",
            Self::Url => "url",
            Self::Thread => "thread",
        }
    }

    pub fn constant(self, name: &str) -> Option<(Type, i64)> {
        if self == Self::Thread {
            return (name == "MAX_THREADS")
                .then_some((Type::Int, crate::THREAD_MAX_THREADS as i64));
        }
        if self != Self::Math {
            return None;
        }
        let value = match name {
            "PI" => std::f64::consts::PI,
            "E" => std::f64::consts::E,
            _ => return None,
        };
        Some((Type::Float, value.to_bits() as i64))
    }

    /// Enumerate public function names, including overloads, in declaration order.
    pub fn function_names(self) -> impl Iterator<Item = &'static str> {
        FUNCTIONS
            .iter()
            .filter(move |f| f.module == self)
            .map(|f| f.name)
            .chain(self.compiler_functions().iter().copied())
    }

    /// Compiler-lowered functions whose signatures are not in the runtime table.
    fn compiler_functions(self) -> &'static [&'static str] {
        match self {
            Self::Json => &["encode", "decode"],
            Self::Test => &["assert", "assert_equal", "assert_throws"],
            Self::Thread => &["spawn", "channel", "count"],
            _ => &[],
        }
    }

    pub fn constant_names(self) -> &'static [&'static str] {
        if self == Self::Math {
            &["PI", "E"]
        } else if self == Self::Thread {
            &["MAX_THREADS"]
        } else {
            &[]
        }
    }

    pub fn functions(self, name: &str) -> impl Iterator<Item = &'static Function> {
        FUNCTIONS
            .iter()
            .filter(move |entry| entry.module == self && entry.name == name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PublicType {
    File,
    TcpStream,
    TcpListener,
    UdpSocket,
    ProcessResult,
    Datagram,
    Json,
    Date,
    Time,
    DateTime,
    Zone,
    Duration,
    Options,
    Response,
    Regex,
    Url,
    ThreadState,
    SharedTcpStream,
}

pub const ZONE_LOCAL: i64 = 0;
pub const ZONE_UTC: i64 = 1;

impl PublicType {
    pub const ALL: [Self; 18] = [
        Self::File,
        Self::TcpStream,
        Self::TcpListener,
        Self::UdpSocket,
        Self::ProcessResult,
        Self::Datagram,
        Self::Json,
        Self::Date,
        Self::Time,
        Self::DateTime,
        Self::Zone,
        Self::Duration,
        Self::Options,
        Self::Response,
        Self::Regex,
        Self::Url,
        Self::ThreadState,
        Self::SharedTcpStream,
    ];

    pub fn module(self) -> Module {
        match self {
            Self::File => Module::Files,
            Self::ProcessResult => Module::System,
            Self::Json => Module::Json,
            Self::Url => Module::Url,
            Self::ThreadState => Module::Thread,
            Self::Regex => Module::Regex,
            Self::Options | Self::Response => Module::Http,
            Self::Date | Self::Time | Self::DateTime | Self::Zone | Self::Duration => {
                Module::Datetime
            }
            _ => Module::Net,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::File => "File",
            Self::TcpStream => "TcpStream",
            Self::SharedTcpStream => "SharedTcpStream",
            Self::TcpListener => "TcpListener",
            Self::UdpSocket => "UdpSocket",
            Self::ProcessResult => "ProcessResult",
            Self::Datagram => "Datagram",
            Self::Json => "Json",
            Self::Regex => "Regex",
            Self::Date => "Date",
            Self::Time => "Time",
            Self::DateTime => "DateTime",
            Self::Zone => "Zone",
            Self::Duration => "Duration",
            Self::Options => "Options",
            Self::Response => "Response",
            Self::Url => "Url",
            Self::ThreadState => "State",
        }
    }

    pub fn named(module: Module, name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|ty| ty.module() == module && ty.name() == name)
    }

    pub fn enum_members(self) -> Option<&'static [(&'static str, i64)]> {
        match self {
            Self::Zone => Some(&[("Local", ZONE_LOCAL), ("Utc", ZONE_UTC)]),
            Self::ThreadState => Some(&[("Running", 0), ("Completed", 1), ("Failed", 2)]),
            _ => None,
        }
    }

    /// Whether this native layout is statically known not to participate in a
    /// reference cycle. Owning handles (such as a dictionary of strings) is
    /// different from owning a path that can lead back to this record.
    pub fn gc_leaf(self) -> bool {
        match self {
            Self::File
            | Self::TcpStream
            | Self::SharedTcpStream
            | Self::TcpListener
            | Self::UdpSocket
            | Self::Json
            | Self::DateTime
            | Self::Zone
            | Self::ThreadState
            | Self::Duration
            | Self::Regex => true,
            Self::ProcessResult
            | Self::Datagram
            | Self::Date
            | Self::Time
            | Self::Options
            | Self::Url
            | Self::Response => self.fields().iter().all(|(_, field)| {
                matches!(
                    field,
                    Type::Int
                        | Type::Float
                        | Type::Bool
                        | Type::String
                        | Type::OptionalString
                        | Type::OptionalInt
                        | Type::Bytes
                        | Type::Strings
                        | Type::StringDict
                        | Type::StringArraysDict
                )
            }),
        }
    }

    pub fn fields(self) -> &'static [(&'static str, Type)] {
        match self {
            Self::ProcessResult => &[
                ("exit_code", Type::OptionalInt),
                ("stdout", Type::Bytes),
                ("stderr", Type::Bytes),
            ],
            Self::Datagram => &[
                ("data", Type::Bytes),
                ("sender_host", Type::String),
                ("sender_port", Type::Int),
            ],
            Self::Date => &[
                ("year", Type::Int),
                ("month", Type::Int),
                ("day", Type::Int),
            ],
            Self::Time => &[
                ("hour", Type::Int),
                ("minute", Type::Int),
                ("second", Type::Int),
            ],
            Self::Options => &[("timeout", Type::Float), ("headers", Type::StringDict)],
            Self::Url => &[
                ("scheme", Type::String),
                ("host", Type::String),
                ("port", Type::OptionalInt),
                ("path", Type::String),
                ("query", Type::OptionalString),
                ("fragment", Type::OptionalString),
            ],
            Self::Response => &[
                ("status", Type::Int),
                ("headers", Type::StringArraysDict),
                ("body_bytes", Type::Bytes),
            ],
            _ => &[],
        }
    }
}

#[derive(Clone, Copy)]
pub enum Type {
    Void,
    Int,
    Float,
    Bool,
    String,
    OptionalString,
    StringStream,
    OptionalInt,
    Bytes,
    Strings,
    StringDict,
    StringArraysDict,
    Public(PublicType),
}

/// Whether a public standard API may run in a worker. Conditional APIs also
/// require the existing static argument/ownership checks and documented
/// external-resource coordination; they do not bypass the worker call graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadSafety {
    Allowed,
    Conditional,
    MainOnly,
}

impl ThreadSafety {
    pub const fn worker_allowed(self) -> bool {
        !matches!(self, Self::MainOnly)
    }
}

pub struct Function {
    pub module: Module,
    pub name: &'static str,
    pub parameters: &'static [Type],
    pub parameter_names: &'static [&'static str],
    pub result: Type,
    pub operation: Operation,
    pub thread_safety: ThreadSafety,
}

macro_rules! functions {
    ($($module:ident . $name:ident ($($formal:ident : $parameter:expr),*) -> $result:expr => $operation:ident, $thread_safety:ident;)*) => {
        const FUNCTIONS: &[Function] = &[$(Function {
            module: Module::$module,
            name: stringify!($name),
            parameters: &[$($parameter),*],
            parameter_names: &[$(stringify!($formal)),*],
            result: $result,
            operation: Operation::$operation,
            thread_safety: ThreadSafety::$thread_safety,
        }),*];
    };
}

use PublicType::*;
use Type::*;

functions! {
    String.len(text: String) -> Int => TextLen, Allowed;
    String.bytelen(text: String) -> Int => Len, Allowed;
    String.charat(text: String, index: Int) -> String => CharAt, Allowed;
    String.substr(text: String, start: Int, count: Int) -> String => Substr, Allowed;
    String.split(text: String, separator: String) -> Strings => TextSplit, Allowed;
    String.join(parts: Strings, separator: String) -> String => TextJoin, Allowed;
    String.trim(text: String) -> String => TextTrim, Allowed;
    String.replace(text: String, old: String, new: String) -> String => TextReplace, Allowed;
    String.find(text: String, part: String) -> OptionalInt => TextFind, Allowed;
    String.starts_with(text: String, prefix: String) -> Bool => TextStartsWith, Allowed;
    String.ends_with(text: String, suffix: String) -> Bool => TextEndsWith, Allowed;
    String.upper(text: String) -> String => TextUpper, Allowed;
    String.lower(text: String) -> String => TextLower, Allowed;
    Http.request_options() -> Public(Options) => HttpOptions, Allowed;
    Http.request_options(timeout: Float) -> Public(Options) => HttpOptions, Allowed;
    Http.request_options(timeout: Float, headers: StringDict) -> Public(Options) => HttpOptions, Allowed;
    Http.get(url: String) -> Public(Response) => HttpGet, Conditional;
    Http.get(url: String, options: Public(Options)) -> Public(Response) => HttpGet, Conditional;
    Http.delete(url: String) -> Public(Response) => HttpDelete, Conditional;
    Http.delete(url: String, options: Public(Options)) -> Public(Response) => HttpDelete, Conditional;
    Http.post(url: String, body: String) -> Public(Response) => HttpPost, Conditional;
    Http.post(url: String, body: Bytes) -> Public(Response) => HttpPost, Conditional;
    Http.post(url: String, body: String, options: Public(Options)) -> Public(Response) => HttpPost, Conditional;
    Http.post(url: String, body: Bytes, options: Public(Options)) -> Public(Response) => HttpPost, Conditional;
    Http.put(url: String, body: String) -> Public(Response) => HttpPut, Conditional;
    Http.put(url: String, body: Bytes) -> Public(Response) => HttpPut, Conditional;
    Http.put(url: String, body: String, options: Public(Options)) -> Public(Response) => HttpPut, Conditional;
    Http.put(url: String, body: Bytes, options: Public(Options)) -> Public(Response) => HttpPut, Conditional;
    Http.patch(url: String, body: String) -> Public(Response) => HttpPatch, Conditional;
    Http.patch(url: String, body: Bytes) -> Public(Response) => HttpPatch, Conditional;
    Http.patch(url: String, body: String, options: Public(Options)) -> Public(Response) => HttpPatch, Conditional;
    Http.patch(url: String, body: Bytes, options: Public(Options)) -> Public(Response) => HttpPatch, Conditional;
    Regex.compile(pattern: String) -> Public(Regex) => RegexCompile, Allowed;
    Regex.is_match(pattern: String, text: String) -> Bool => RegexIsMatch, Allowed;
    Regex.is_match(pattern: Public(Regex), text: String) -> Bool => RegexIsMatch, Allowed;
    Regex.find(pattern: String, text: String) -> OptionalString => RegexFind, Allowed;
    Regex.find(pattern: Public(Regex), text: String) -> OptionalString => RegexFind, Allowed;
    Regex.find_all(pattern: String, text: String) -> Strings => RegexFindAll, Allowed;
    Regex.find_all(pattern: Public(Regex), text: String) -> Strings => RegexFindAll, Allowed;
    Regex.replace(pattern: String, text: String, replacement: String) -> String => RegexReplace, Allowed;
    Regex.replace(pattern: Public(Regex), text: String, replacement: String) -> String => RegexReplace, Allowed;
    Regex.split(pattern: String, text: String) -> Strings => RegexSplit, Allowed;
    Regex.split(pattern: Public(Regex), text: String) -> Strings => RegexSplit, Allowed;
    Json.parse(text: String) -> Public(Json) => JsonParse, Allowed;
    Json.stringify(value: Public(Json)) -> String => JsonStringify, Allowed;
    Json.null() -> Public(Json) => JsonNull, Allowed;
    Json.bool(value: Bool) -> Public(Json) => JsonBool, Allowed;
    Json.number(value: Int) -> Public(Json) => JsonInt, Allowed;
    Json.number(value: Float) -> Public(Json) => JsonFloat, Allowed;
    Json.string(value: String) -> Public(Json) => JsonString, Allowed;
    Json.array() -> Public(Json) => JsonArray, Allowed;
    Json.object() -> Public(Json) => JsonObject, Allowed;
    Json.as_int(value: Public(Json)) -> Int => JsonAsInt, Allowed;
    Json.as_float(value: Public(Json)) -> Float => JsonAsFloat, Allowed;
    Json.as_string(value: Public(Json)) -> String => JsonAsString, Allowed;
    Json.as_bool(value: Public(Json)) -> Bool => JsonAsBool, Allowed;
    Json.set(target: Public(Json), index: Int, value: Public(Json)) -> Void => JsonSetIndex, Allowed;
    Json.set(target: Public(Json), key: String, value: Public(Json)) -> Void => JsonSetKey, Allowed;
    Json.append(target: Public(Json), value: Public(Json)) -> Void => JsonAppend, Allowed;
    Datetime.now() -> Public(DateTime) => DateNow, Allowed;
    Datetime.date(value: Public(DateTime)) -> Public(Date) => DateFromInstant, Allowed;
    Datetime.date(value: Public(DateTime), zone: Public(Zone)) -> Public(Date) => DateFromInstant, Allowed;
    Datetime.date(year: Int, month: Int, day: Int) -> Public(Date) => DateConstruct, Allowed;
    Datetime.time(hour: Int, minute: Int, second: Int) -> Public(Time) => TimeConstruct, Allowed;
    Datetime.datetime(year: Int, month: Int, day: Int, hour: Int, minute: Int, second: Int) -> Public(DateTime) => DateTimeLocal, Allowed;
    Datetime.datetime(year: Int, month: Int, day: Int, hour: Int, minute: Int, second: Int, zone: Public(Zone)) -> Public(DateTime) => DateTimeInZone, Allowed;
    Datetime.format(value: Public(DateTime), pattern: String) -> String => DateFormat, Allowed;
    Datetime.format(value: Public(DateTime), pattern: String, zone: Public(Zone)) -> String => DateFormatInZone, Allowed;
    Datetime.parse_rfc3339(text: String) -> Public(DateTime) => DateParseRfc3339, Allowed;
    Datetime.format_rfc3339(value: Public(DateTime)) -> String => DateFormatRfc3339, Allowed;
    Datetime.days(count: Int) -> Public(Duration) => DurationDays, Allowed;
    Datetime.hours(count: Int) -> Public(Duration) => DurationHours, Allowed;
    Datetime.seconds(count: Float) -> Public(Duration) => DurationSeconds, Allowed;
    Datetime.total_seconds(value: Public(Duration)) -> Float => DurationTotal, Allowed;
    Math.floor(x: Float) -> Float => MathFloor, Allowed;
    Math.ceil(x: Float) -> Float => MathCeil, Allowed;
    Math.round(x: Float) -> Float => MathRound, Allowed;
    Math.abs(x: Int) -> Int => MathAbsInt, Allowed;
    Math.abs(x: Float) -> Float => MathAbsFloat, Allowed;
    Math.sqrt(x: Float) -> Float => MathSqrt, Allowed;
    Math.sin(x: Float) -> Float => MathSin, Allowed;
    Math.cos(x: Float) -> Float => MathCos, Allowed;
    Math.tan(x: Float) -> Float => MathTan, Allowed;
    Math.log(x: Float) -> Float => MathLog, Allowed;
    Math.log10(x: Float) -> Float => MathLog10, Allowed;
    Math.exp(x: Float) -> Float => MathExp, Allowed;
    Math.pow(x: Float, y: Float) -> Float => MathPow, Allowed;
    Math.atan2(y: Float, x: Float) -> Float => MathAtan2, Allowed;
    Math.min(a: Int, b: Int) -> Int => MathMinInt, Allowed;
    Math.min(a: Float, b: Float) -> Float => MathMinFloat, Allowed;
    Math.max(a: Int, b: Int) -> Int => MathMaxInt, Allowed;
    Math.max(a: Float, b: Float) -> Float => MathMaxFloat, Allowed;
    Math.clamp(x: Int, min: Int, max: Int) -> Int => MathClampInt, Allowed;
    Math.clamp(x: Float, min: Float, max: Float) -> Float => MathClampFloat, Allowed;
    Random.seed(seed: Int) -> Void => RandomSeed, Allowed;
    Random.int(min: Int, max: Int) -> Int => RandomInt, Allowed;
    Random.float() -> Float => RandomFloat, Allowed;
    Gc.collect() -> Int => GcCollect, Allowed;
    Gc.pending() -> Bool => GcPending, Allowed;
    System.exit(code: Int) -> Void => SystemExit, MainOnly;
    System.exit(code: Int, now: Bool) -> Void => SystemExit, MainOnly;
    System.os() -> String => SystemOs, Allowed;
    System.monotonic_ns() -> Int => SystemMonotonic, Allowed;
    System.sleep(seconds: Float) -> Void => SystemSleep, Allowed;
    System.run(program: String, args: Strings) -> Public(ProcessResult) => SystemRun, Conditional;
    System.run(program: String, args: Strings, input: Bytes) -> Public(ProcessResult) => SystemRun, Conditional;
    Env.get(name: String) -> OptionalString => EnvGet, Allowed;
    Env.set(name: String, value: String) -> Void => EnvSet, Allowed;
    Env.unset(name: String) -> Void => EnvUnset, Allowed;
    Env.args() -> Strings => EnvArgs, Allowed;
    Path.join(base: String, part: String) -> String => PathJoin, Allowed;
    Path.basename(value: String) -> String => PathBasename, Allowed;
    Path.dirname(value: String) -> String => PathDirname, Allowed;
    Path.extension(value: String) -> OptionalString => PathExtension, Allowed;
    Path.is_absolute(value: String) -> Bool => PathIsAbsolute, Allowed;
    Files.read_text(path: String) -> String => FilesReadText, Conditional;
    Files.write_text(path: String, text: String) -> Void => FilesWriteText, Conditional;
    Files.read_bytes(path: String) -> Bytes => FilesReadBytes, Conditional;
    Files.write_bytes(path: String, data: Bytes) -> Void => FilesWriteBytes, Conditional;
    Files.open(path: String, mode: String) -> Public(File) => FilesOpen, Conditional;
    Files.close(handle: Public(File)) -> Void => FilesClose, Conditional;
    Files.read_line(handle: Public(File)) -> OptionalString => FilesReadLine, Conditional;
    Files.lines(path: String) -> StringStream => FilesLines, Conditional;
    Files.size(path: String) -> Int => FilesSize, Conditional;
    Files.copy(source: String, destination: String) -> Void => FilesCopy, Conditional;
    Files.rename(source: String, destination: String) -> Void => FilesRename, Conditional;
    Files.remove(path: String) -> Void => FilesRemove, Conditional;
    Files.read(handle: Public(File), count: Int) -> Bytes => FilesRead, Conditional;
    Files.write(handle: Public(File), data: Bytes) -> Void => FilesWrite, Conditional;
    Files.exists(path: String) -> Bool => FilesExists, Conditional;
    Files.is_dir(path: String) -> Bool => FilesIsDir, Conditional;
    Files.list_dir(path: String) -> Strings => FilesListDir, Conditional;
    Files.create_dir(path: String) -> Void => FilesCreateDir, Conditional;
    Net.tcp_connect(host: String, port: Int) -> Public(TcpStream) => TcpConnect, Conditional;
    Net.tcp_share(stream: Public(TcpStream)) -> Public(SharedTcpStream) => TcpShare, Conditional;
    Net.tcp_read(stream: Public(SharedTcpStream), count: Int) -> Bytes => TcpSharedRead, Conditional;
    Net.tcp_write(stream: Public(SharedTcpStream), data: Bytes) -> Void => TcpSharedWrite, Conditional;
    Net.tcp_close(target: Public(SharedTcpStream)) -> Void => TcpSharedClose, Conditional;
    Net.tcp_read(stream: Public(TcpStream), count: Int) -> Bytes => TcpRead, Conditional;
    Net.tcp_write(stream: Public(TcpStream), data: Bytes) -> Void => TcpWrite, Conditional;
    Net.tcp_close(target: Public(TcpStream)) -> Void => TcpClose, Conditional;
    Net.tcp_close(target: Public(TcpListener)) -> Void => TcpClose, Conditional;
    Net.tcp_listen(host: String, port: Int) -> Public(TcpListener) => TcpListen, Conditional;
    Net.tcp_accept(listener: Public(TcpListener)) -> Public(TcpStream) => TcpAccept, Conditional;
    Net.tcp_accept(listener: Public(TcpListener), timeout: Float) -> Public(TcpStream) => TcpAcceptTimeout, Conditional;
    Net.tcp_local_port(listener: Public(TcpListener)) -> Int => TcpLocalPort, Conditional;
    Net.udp_bind(host: String, port: Int) -> Public(UdpSocket) => UdpBind, Conditional;
    Net.udp_local_port(socket: Public(UdpSocket)) -> Int => UdpLocalPort, Conditional;
    Net.udp_send(socket: Public(UdpSocket), host: String, port: Int, data: Bytes) -> Void => UdpSend, Conditional;
    Net.udp_recv(socket: Public(UdpSocket)) -> Public(Datagram) => UdpRecv, Conditional;
    Net.udp_close(socket: Public(UdpSocket)) -> Void => UdpClose, Conditional;
    Base64.encode(data: Bytes) -> String => Base64Encode, Allowed;
    Base64.decode(text: String) -> Bytes => Base64Decode, Allowed;
    Url.parse(text: String) -> Public(Url) => UrlParse, Allowed;
    Url.escape(text: String) -> String => UrlEscape, Allowed;
    Url.unescape(text: String) -> String => UrlUnescape, Allowed;
}

/// Return the public declaration's worker permission. Compiler-only operations
/// have no table entry and must be classified by the compiler's exhaustive
/// operation policy. Overloads sharing an operation must agree on permission.
pub fn thread_allowed_operation(op: Operation) -> Option<bool> {
    FUNCTIONS
        .iter()
        .find(|entry| entry.operation == op)
        .map(|entry| entry.thread_safety.worker_allowed())
}

#[cfg(test)]
mod thread_reference_tests {
    use super::*;
    use std::{
        collections::{BTreeMap, BTreeSet},
        string::String,
    };

    const REFERENCE: &str = include_str!("../../../docs/XBN-THREAD-SAFETY-REFERENCE.md");

    fn rows(section: &str) -> Vec<Vec<&'static str>> {
        let begin = format!("<!-- {section}-begin -->");
        let end = format!("<!-- {section}-end -->");
        let (_, body) = REFERENCE
            .split_once(&begin)
            .expect("reference begin marker");
        let (body, _) = body.split_once(&end).expect("reference end marker");
        body.lines()
            .filter(|line| line.starts_with("| `"))
            .map(|line| {
                line.trim_matches('|')
                    .split('|')
                    .map(|cell| cell.trim().trim_matches('`'))
                    .collect()
            })
            .collect()
    }

    fn type_name(ty: Type) -> String {
        match ty {
            Type::Void => "void",
            Type::Int => "int",
            Type::Float => "float",
            Type::Bool => "bool",
            Type::String => "str",
            Type::OptionalString => "str?",
            Type::StringStream => "stream[str]",
            Type::OptionalInt => "int?",
            Type::Bytes => "bytes",
            Type::Strings => "str[]",
            Type::StringDict => "dict[str,str]",
            Type::StringArraysDict => "dict[str,str[]]",
            Type::Public(public) => {
                return format!("{}.{}", public.module().name(), public.name());
            }
        }
        .into()
    }

    fn nominal_name(ty: PublicType) -> String {
        format!("{}.{}", ty.module().name(), ty.name())
    }

    fn classification(safety: ThreadSafety) -> &'static str {
        match safety {
            ThreadSafety::Allowed => "利用可",
            ThreadSafety::Conditional => "条件付き",
            ThreadSafety::MainOnly => "mainのみ",
        }
    }

    fn compare(section: &str, expected: BTreeSet<Vec<String>>) {
        let actual_rows = rows(section);
        let actual: BTreeSet<Vec<String>> = actual_rows
            .iter()
            .map(|row| row.iter().map(|s| (*s).to_owned()).collect())
            .collect();
        assert_eq!(actual_rows.len(), actual.len(), "duplicate rows: {section}");
        assert_eq!(expected, actual, "thread-safety reference: {section}");
    }

    #[test]
    fn all_public_function_signatures_and_thread_permissions_match_the_reference() {
        let mut permission = BTreeMap::new();
        let expected: BTreeSet<_> = FUNCTIONS
            .iter()
            .map(|f| {
                let allowed = f.thread_safety.worker_allowed();
                if let Some(previous) = permission.insert(f.operation as i64, allowed) {
                    assert_eq!(
                        previous,
                        allowed,
                        "conflicting overload: {}.{}",
                        f.module.name(),
                        f.name
                    );
                }
                assert_eq!(thread_allowed_operation(f.operation), Some(allowed));
                let parameters = if f.parameters.is_empty() {
                    "()".to_owned()
                } else {
                    f.parameters
                        .iter()
                        .copied()
                        .map(type_name)
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                vec![
                    format!("{}.{}", f.module.name(), f.name),
                    parameters,
                    type_name(f.result),
                    classification(f.thread_safety).into(),
                ]
            })
            .collect();
        assert_eq!(expected.len(), FUNCTIONS.len(), "duplicate ABI signature");
        compare("abi-functions", expected);
    }

    #[test]
    fn all_compiler_lowered_names_are_documented() {
        let expected: BTreeSet<_> = Module::ALL
            .iter()
            .flat_map(|module| {
                module
                    .compiler_functions()
                    .iter()
                    .map(|name| format!("{}.{}", module.name(), name))
            })
            .collect();
        let actual: BTreeSet<_> = rows("compiler-functions")
            .into_iter()
            .map(|row| row[0].to_owned())
            .collect();
        assert_eq!(expected, actual);
    }

    #[test]
    fn all_public_constants_enum_members_fields_and_exception_constructors_are_documented() {
        let mut constants = BTreeSet::new();
        for module in Module::ALL {
            for name in module.constant_names() {
                let (ty, _) = module.constant(name).expect("constant declaration");
                constants.insert(vec![
                    format!("{}.{}", module.name(), name),
                    type_name(ty),
                    "利用可".into(),
                ]);
            }
        }
        let mut fields = BTreeSet::new();
        for ty in PublicType::ALL {
            let nominal = nominal_name(ty);
            if let Some(members) = ty.enum_members() {
                for (name, _) in members {
                    constants.insert(vec![
                        format!("{nominal}.{name}"),
                        nominal.clone(),
                        "利用可".into(),
                    ]);
                }
            }
            for (name, field) in ty.fields() {
                fields.insert(vec![
                    format!("{nominal}.{name}"),
                    type_name(*field),
                    "利用可".into(),
                ]);
            }
        }
        compare("constants", constants);
        compare("fields", fields);
        let public: BTreeSet<_> = PublicType::ALL.into_iter().map(nominal_name).collect();
        let type_rows = rows("types");
        let actual: BTreeSet<_> = type_rows
            .iter()
            .map(|row| row[0].to_owned())
            .filter(|name| !name.contains('['))
            .collect();
        assert_eq!(public, actual, "standard nominal types");
        assert!(
            type_rows
                .iter()
                .all(|row| matches!(row[1], "利用可" | "条件付き" | "mainのみ")
                    && !row[2].is_empty())
        );
        let exceptions: BTreeSet<_> = crate::ExceptionKind::ALL
            .into_iter()
            .map(|kind| {
                let name = kind.name();
                vec![
                    name.to_owned(),
                    format!("(message: str) -> {name}"),
                    "利用可".into(),
                ]
            })
            .collect();
        compare("exceptions", exceptions);
    }
}
