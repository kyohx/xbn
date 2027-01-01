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
        }
    }

    pub fn constant(self, name: &str) -> Option<(Type, i64)> {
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
            _ => &[],
        }
    }

    pub fn constant_names(self) -> &'static [&'static str] {
        if self == Self::Math {
            &["PI", "E"]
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
}

pub const ZONE_LOCAL: i64 = 0;
pub const ZONE_UTC: i64 = 1;

impl PublicType {
    pub const ALL: [Self; 16] = [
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
    ];

    pub fn module(self) -> Module {
        match self {
            Self::File => Module::Files,
            Self::ProcessResult => Module::System,
            Self::Json => Module::Json,
            Self::Url => Module::Url,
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
            | Self::TcpListener
            | Self::UdpSocket
            | Self::Json
            | Self::DateTime
            | Self::Zone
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

pub struct Function {
    pub module: Module,
    pub name: &'static str,
    pub parameters: &'static [Type],
    pub parameter_names: &'static [&'static str],
    pub result: Type,
    pub operation: Operation,
}

macro_rules! functions {
    ($($module:ident . $name:ident ($($formal:ident : $parameter:expr),*) -> $result:expr => $operation:ident;)*) => {
        const FUNCTIONS: &[Function] = &[$(Function {
            module: Module::$module,
            name: stringify!($name),
            parameters: &[$($parameter),*],
            parameter_names: &[$(stringify!($formal)),*],
            result: $result,
            operation: Operation::$operation,
        }),*];
    };
}

use PublicType::*;
use Type::*;

functions! {
    String.len(text: String) -> Int => TextLen;
    String.bytelen(text: String) -> Int => Len;
    String.charat(text: String, index: Int) -> String => CharAt;
    String.substr(text: String, start: Int, count: Int) -> String => Substr;
    String.split(text: String, separator: String) -> Strings => TextSplit;
    String.join(parts: Strings, separator: String) -> String => TextJoin;
    String.trim(text: String) -> String => TextTrim;
    String.replace(text: String, old: String, new: String) -> String => TextReplace;
    String.find(text: String, part: String) -> OptionalInt => TextFind;
    String.starts_with(text: String, prefix: String) -> Bool => TextStartsWith;
    String.ends_with(text: String, suffix: String) -> Bool => TextEndsWith;
    String.upper(text: String) -> String => TextUpper;
    String.lower(text: String) -> String => TextLower;
    Http.request_options() -> Public(Options) => HttpOptions;
    Http.request_options(timeout: Float) -> Public(Options) => HttpOptions;
    Http.request_options(timeout: Float, headers: StringDict) -> Public(Options) => HttpOptions;
    Http.get(url: String) -> Public(Response) => HttpGet;
    Http.get(url: String, options: Public(Options)) -> Public(Response) => HttpGet;
    Http.delete(url: String) -> Public(Response) => HttpDelete;
    Http.delete(url: String, options: Public(Options)) -> Public(Response) => HttpDelete;
    Http.post(url: String, body: String) -> Public(Response) => HttpPost;
    Http.post(url: String, body: Bytes) -> Public(Response) => HttpPost;
    Http.post(url: String, body: String, options: Public(Options)) -> Public(Response) => HttpPost;
    Http.post(url: String, body: Bytes, options: Public(Options)) -> Public(Response) => HttpPost;
    Http.put(url: String, body: String) -> Public(Response) => HttpPut;
    Http.put(url: String, body: Bytes) -> Public(Response) => HttpPut;
    Http.put(url: String, body: String, options: Public(Options)) -> Public(Response) => HttpPut;
    Http.put(url: String, body: Bytes, options: Public(Options)) -> Public(Response) => HttpPut;
    Http.patch(url: String, body: String) -> Public(Response) => HttpPatch;
    Http.patch(url: String, body: Bytes) -> Public(Response) => HttpPatch;
    Http.patch(url: String, body: String, options: Public(Options)) -> Public(Response) => HttpPatch;
    Http.patch(url: String, body: Bytes, options: Public(Options)) -> Public(Response) => HttpPatch;
    Regex.compile(pattern: String) -> Public(Regex) => RegexCompile;
    Regex.is_match(pattern: String, text: String) -> Bool => RegexIsMatch;
    Regex.is_match(pattern: Public(Regex), text: String) -> Bool => RegexIsMatch;
    Regex.find(pattern: String, text: String) -> OptionalString => RegexFind;
    Regex.find(pattern: Public(Regex), text: String) -> OptionalString => RegexFind;
    Regex.find_all(pattern: String, text: String) -> Strings => RegexFindAll;
    Regex.find_all(pattern: Public(Regex), text: String) -> Strings => RegexFindAll;
    Regex.replace(pattern: String, text: String, replacement: String) -> String => RegexReplace;
    Regex.replace(pattern: Public(Regex), text: String, replacement: String) -> String => RegexReplace;
    Regex.split(pattern: String, text: String) -> Strings => RegexSplit;
    Regex.split(pattern: Public(Regex), text: String) -> Strings => RegexSplit;
    Json.parse(text: String) -> Public(Json) => JsonParse;
    Json.stringify(value: Public(Json)) -> String => JsonStringify;
    Json.null() -> Public(Json) => JsonNull;
    Json.bool(value: Bool) -> Public(Json) => JsonBool;
    Json.number(value: Int) -> Public(Json) => JsonInt;
    Json.number(value: Float) -> Public(Json) => JsonFloat;
    Json.string(value: String) -> Public(Json) => JsonString;
    Json.array() -> Public(Json) => JsonArray;
    Json.object() -> Public(Json) => JsonObject;
    Json.as_int(value: Public(Json)) -> Int => JsonAsInt;
    Json.as_float(value: Public(Json)) -> Float => JsonAsFloat;
    Json.as_string(value: Public(Json)) -> String => JsonAsString;
    Json.as_bool(value: Public(Json)) -> Bool => JsonAsBool;
    Json.set(target: Public(Json), index: Int, value: Public(Json)) -> Void => JsonSetIndex;
    Json.set(target: Public(Json), key: String, value: Public(Json)) -> Void => JsonSetKey;
    Json.append(target: Public(Json), value: Public(Json)) -> Void => JsonAppend;
    Datetime.now() -> Public(DateTime) => DateNow;
    Datetime.date(value: Public(DateTime)) -> Public(Date) => DateFromInstant;
    Datetime.date(value: Public(DateTime), zone: Public(Zone)) -> Public(Date) => DateFromInstant;
    Datetime.date(year: Int, month: Int, day: Int) -> Public(Date) => DateConstruct;
    Datetime.time(hour: Int, minute: Int, second: Int) -> Public(Time) => TimeConstruct;
    Datetime.datetime(year: Int, month: Int, day: Int, hour: Int, minute: Int, second: Int) -> Public(DateTime) => DateTimeLocal;
    Datetime.datetime(year: Int, month: Int, day: Int, hour: Int, minute: Int, second: Int, zone: Public(Zone)) -> Public(DateTime) => DateTimeInZone;
    Datetime.format(value: Public(DateTime), pattern: String) -> String => DateFormat;
    Datetime.format(value: Public(DateTime), pattern: String, zone: Public(Zone)) -> String => DateFormatInZone;
    Datetime.parse_rfc3339(text: String) -> Public(DateTime) => DateParseRfc3339;
    Datetime.format_rfc3339(value: Public(DateTime)) -> String => DateFormatRfc3339;
    Datetime.days(count: Int) -> Public(Duration) => DurationDays;
    Datetime.hours(count: Int) -> Public(Duration) => DurationHours;
    Datetime.seconds(count: Float) -> Public(Duration) => DurationSeconds;
    Datetime.total_seconds(value: Public(Duration)) -> Float => DurationTotal;
    Math.floor(x: Float) -> Float => MathFloor;
    Math.ceil(x: Float) -> Float => MathCeil;
    Math.round(x: Float) -> Float => MathRound;
    Math.abs(x: Int) -> Int => MathAbsInt;
    Math.abs(x: Float) -> Float => MathAbsFloat;
    Math.sqrt(x: Float) -> Float => MathSqrt;
    Math.sin(x: Float) -> Float => MathSin;
    Math.cos(x: Float) -> Float => MathCos;
    Math.tan(x: Float) -> Float => MathTan;
    Math.log(x: Float) -> Float => MathLog;
    Math.log10(x: Float) -> Float => MathLog10;
    Math.exp(x: Float) -> Float => MathExp;
    Math.pow(x: Float, y: Float) -> Float => MathPow;
    Math.atan2(y: Float, x: Float) -> Float => MathAtan2;
    Math.min(a: Int, b: Int) -> Int => MathMinInt;
    Math.min(a: Float, b: Float) -> Float => MathMinFloat;
    Math.max(a: Int, b: Int) -> Int => MathMaxInt;
    Math.max(a: Float, b: Float) -> Float => MathMaxFloat;
    Math.clamp(x: Int, min: Int, max: Int) -> Int => MathClampInt;
    Math.clamp(x: Float, min: Float, max: Float) -> Float => MathClampFloat;
    Random.seed(seed: Int) -> Void => RandomSeed;
    Random.int(min: Int, max: Int) -> Int => RandomInt;
    Random.float() -> Float => RandomFloat;
    Gc.collect() -> Int => GcCollect;
    Gc.pending() -> Bool => GcPending;
    System.exit(code: Int) -> Void => SystemExit;
    System.exit(code: Int, now: Bool) -> Void => SystemExit;
    System.os() -> String => SystemOs;
    System.monotonic_ns() -> Int => SystemMonotonic;
    System.sleep(seconds: Float) -> Void => SystemSleep;
    System.run(program: String, args: Strings) -> Public(ProcessResult) => SystemRun;
    System.run(program: String, args: Strings, input: Bytes) -> Public(ProcessResult) => SystemRun;
    Env.get(name: String) -> OptionalString => EnvGet;
    Env.set(name: String, value: String) -> Void => EnvSet;
    Env.unset(name: String) -> Void => EnvUnset;
    Env.args() -> Strings => EnvArgs;
    Path.join(base: String, part: String) -> String => PathJoin;
    Path.basename(value: String) -> String => PathBasename;
    Path.dirname(value: String) -> String => PathDirname;
    Path.extension(value: String) -> OptionalString => PathExtension;
    Path.is_absolute(value: String) -> Bool => PathIsAbsolute;
    Files.read_text(path: String) -> String => FilesReadText;
    Files.write_text(path: String, text: String) -> Void => FilesWriteText;
    Files.read_bytes(path: String) -> Bytes => FilesReadBytes;
    Files.write_bytes(path: String, data: Bytes) -> Void => FilesWriteBytes;
    Files.open(path: String, mode: String) -> Public(File) => FilesOpen;
    Files.close(handle: Public(File)) -> Void => FilesClose;
    Files.read_line(handle: Public(File)) -> OptionalString => FilesReadLine;
    Files.lines(path: String) -> StringStream => FilesLines;
    Files.size(path: String) -> Int => FilesSize;
    Files.copy(source: String, destination: String) -> Void => FilesCopy;
    Files.rename(source: String, destination: String) -> Void => FilesRename;
    Files.remove(path: String) -> Void => FilesRemove;
    Files.read(handle: Public(File), count: Int) -> Bytes => FilesRead;
    Files.write(handle: Public(File), data: Bytes) -> Void => FilesWrite;
    Files.exists(path: String) -> Bool => FilesExists;
    Files.is_dir(path: String) -> Bool => FilesIsDir;
    Files.list_dir(path: String) -> Strings => FilesListDir;
    Files.create_dir(path: String) -> Void => FilesCreateDir;
    Net.tcp_connect(host: String, port: Int) -> Public(TcpStream) => TcpConnect;
    Net.tcp_read(stream: Public(TcpStream), count: Int) -> Bytes => TcpRead;
    Net.tcp_write(stream: Public(TcpStream), data: Bytes) -> Void => TcpWrite;
    Net.tcp_close(target: Public(TcpStream)) -> Void => TcpClose;
    Net.tcp_close(target: Public(TcpListener)) -> Void => TcpClose;
    Net.tcp_listen(host: String, port: Int) -> Public(TcpListener) => TcpListen;
    Net.tcp_accept(listener: Public(TcpListener)) -> Public(TcpStream) => TcpAccept;
    Net.tcp_local_port(listener: Public(TcpListener)) -> Int => TcpLocalPort;
    Net.udp_bind(host: String, port: Int) -> Public(UdpSocket) => UdpBind;
    Net.udp_local_port(socket: Public(UdpSocket)) -> Int => UdpLocalPort;
    Net.udp_send(socket: Public(UdpSocket), host: String, port: Int, data: Bytes) -> Void => UdpSend;
    Net.udp_recv(socket: Public(UdpSocket)) -> Public(Datagram) => UdpRecv;
    Net.udp_close(socket: Public(UdpSocket)) -> Void => UdpClose;
    Base64.encode(data: Bytes) -> String => Base64Encode;
    Base64.decode(text: String) -> Bytes => Base64Decode;
    Url.parse(text: String) -> Public(Url) => UrlParse;
    Url.escape(text: String) -> String => UrlEscape;
    Url.unescape(text: String) -> String => UrlUnescape;
}
