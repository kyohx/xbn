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

    pub fn functions(self, name: &str) -> impl Iterator<Item = &'static Function> {
        FUNCTIONS
            .iter()
            .filter(move |entry| entry.module == self && entry.name == name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
}

pub const ZONE_LOCAL: i64 = 0;
pub const ZONE_UTC: i64 = 1;

impl PublicType {
    pub fn module(self) -> Module {
        match self {
            Self::File => Module::Files,
            Self::ProcessResult => Module::System,
            Self::Json => Module::Json,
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
        }
    }

    pub fn named(module: Module, name: &str) -> Option<Self> {
        [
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
        ]
        .into_iter()
        .find(|ty| ty.module() == module && ty.name() == name)
    }

    pub fn enum_members(self) -> Option<&'static [(&'static str, i64)]> {
        match self {
            Self::Zone => Some(&[("Local", ZONE_LOCAL), ("Utc", ZONE_UTC)]),
            _ => None,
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
            Self::Response => &[
                ("status", Type::Int),
                ("headers", Type::StringArraysDict),
                ("body", Type::OptionalString),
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
    pub result: Type,
    pub operation: Operation,
}

macro_rules! functions {
    ($($module:ident . $name:ident ($($parameter:expr),*) -> $result:expr => $operation:ident;)*) => {
        const FUNCTIONS: &[Function] = &[$(Function {
            module: Module::$module,
            name: stringify!($name),
            parameters: &[$($parameter),*],
            result: $result,
            operation: Operation::$operation,
        }),*];
    };
}

use PublicType::*;
use Type::*;

functions! {
    String.len(String) -> Int => TextLen;
    String.bytelen(String) -> Int => Len;
    String.charat(String, Int) -> String => CharAt;
    String.substr(String, Int, Int) -> String => Substr;
    Http.default_options() -> Public(Options) => HttpOptions;
    Http.get(String) -> Public(Response) => HttpGet;
    Http.get(String, Public(Options)) -> Public(Response) => HttpGet;
    Http.delete(String) -> Public(Response) => HttpDelete;
    Http.delete(String, Public(Options)) -> Public(Response) => HttpDelete;
    Http.post(String, String) -> Public(Response) => HttpPost;
    Http.post(String, Bytes) -> Public(Response) => HttpPost;
    Http.post(String, String, Public(Options)) -> Public(Response) => HttpPost;
    Http.post(String, Bytes, Public(Options)) -> Public(Response) => HttpPost;
    Http.put(String, String) -> Public(Response) => HttpPut;
    Http.put(String, Bytes) -> Public(Response) => HttpPut;
    Http.put(String, String, Public(Options)) -> Public(Response) => HttpPut;
    Http.put(String, Bytes, Public(Options)) -> Public(Response) => HttpPut;
    Http.patch(String, String) -> Public(Response) => HttpPatch;
    Http.patch(String, Bytes) -> Public(Response) => HttpPatch;
    Http.patch(String, String, Public(Options)) -> Public(Response) => HttpPatch;
    Http.patch(String, Bytes, Public(Options)) -> Public(Response) => HttpPatch;
    Regex.compile(String) -> Public(Regex) => RegexCompile;
    Regex.is_match(String, String) -> Bool => RegexIsMatch;
    Regex.is_match(Public(Regex), String) -> Bool => RegexIsMatch;
    Regex.find(String, String) -> OptionalString => RegexFind;
    Regex.find(Public(Regex), String) -> OptionalString => RegexFind;
    Json.parse(String) -> Public(Json) => JsonParse;
    Json.stringify(Public(Json)) -> String => JsonStringify;
    Json.null() -> Public(Json) => JsonNull;
    Json.bool(Bool) -> Public(Json) => JsonBool;
    Json.number(Int) -> Public(Json) => JsonInt;
    Json.number(Float) -> Public(Json) => JsonFloat;
    Json.string(String) -> Public(Json) => JsonString;
    Json.array() -> Public(Json) => JsonArray;
    Json.object() -> Public(Json) => JsonObject;
    Json.as_int(Public(Json)) -> Int => JsonAsInt;
    Json.as_float(Public(Json)) -> Float => JsonAsFloat;
    Json.as_string(Public(Json)) -> String => JsonAsString;
    Json.as_bool(Public(Json)) -> Bool => JsonAsBool;
    Json.set(Public(Json), Int, Public(Json)) -> Void => JsonSetIndex;
    Json.set(Public(Json), String, Public(Json)) -> Void => JsonSetKey;
    Json.append(Public(Json), Public(Json)) -> Void => JsonAppend;
    Datetime.now() -> Public(DateTime) => DateNow;
    Datetime.date(Public(DateTime)) -> Public(Date) => DateFromInstant;
    Datetime.date(Public(DateTime), Public(Zone)) -> Public(Date) => DateFromInstant;
    Datetime.date(Int, Int, Int) -> Public(Date) => DateConstruct;
    Datetime.time(Int, Int, Int) -> Public(Time) => TimeConstruct;
    Datetime.datetime(Int, Int, Int, Int, Int, Int) -> Public(DateTime) => DateTimeLocal;
    Datetime.datetime(Int, Int, Int, Int, Int, Int, Public(Zone)) -> Public(DateTime) => DateTimeInZone;
    Datetime.format(Public(DateTime), String) -> String => DateFormat;
    Datetime.format(Public(DateTime), String, Public(Zone)) -> String => DateFormatInZone;
    Datetime.parse_rfc3339(String) -> Public(DateTime) => DateParseRfc3339;
    Datetime.format_rfc3339(Public(DateTime)) -> String => DateFormatRfc3339;
    Datetime.days(Int) -> Public(Duration) => DurationDays;
    Datetime.hours(Int) -> Public(Duration) => DurationHours;
    Datetime.seconds(Float) -> Public(Duration) => DurationSeconds;
    Datetime.total_seconds(Public(Duration)) -> Float => DurationTotal;
    Math.floor(Float) -> Float => MathFloor;
    Math.ceil(Float) -> Float => MathCeil;
    Math.round(Float) -> Float => MathRound;
    Math.abs(Int) -> Int => MathAbsInt;
    Math.abs(Float) -> Float => MathAbsFloat;
    Math.sqrt(Float) -> Float => MathSqrt;
    Math.sin(Float) -> Float => MathSin;
    Math.cos(Float) -> Float => MathCos;
    Math.tan(Float) -> Float => MathTan;
    Random.seed(Int) -> Void => RandomSeed;
    Random.int(Int, Int) -> Int => RandomInt;
    Random.float() -> Float => RandomFloat;
    System.exit(Int) -> Void => SystemExit;
    System.os() -> String => SystemOs;
    System.monotonic_ns() -> Int => SystemMonotonic;
    System.run(String, Strings) -> Public(ProcessResult) => SystemRun;
    System.run(String, Strings, Bytes) -> Public(ProcessResult) => SystemRun;
    Env.get(String) -> OptionalString => EnvGet;
    Env.set(String, String) -> Void => EnvSet;
    Env.unset(String) -> Void => EnvUnset;
    Env.args() -> Strings => EnvArgs;
    Path.join(String, String) -> String => PathJoin;
    Path.basename(String) -> String => PathBasename;
    Path.dirname(String) -> String => PathDirname;
    Path.extension(String) -> OptionalString => PathExtension;
    Path.is_absolute(String) -> Bool => PathIsAbsolute;
    Files.read_text(String) -> String => FilesReadText;
    Files.write_text(String, String) -> Void => FilesWriteText;
    Files.read_bytes(String) -> Bytes => FilesReadBytes;
    Files.write_bytes(String, Bytes) -> Void => FilesWriteBytes;
    Files.open(String, String) -> Public(File) => FilesOpen;
    Files.close(Public(File)) -> Void => FilesClose;
    Files.read(Public(File), Int) -> Bytes => FilesRead;
    Files.write(Public(File), Bytes) -> Void => FilesWrite;
    Files.exists(String) -> Bool => FilesExists;
    Files.is_dir(String) -> Bool => FilesIsDir;
    Files.list_dir(String) -> Strings => FilesListDir;
    Files.create_dir(String) -> Void => FilesCreateDir;
    Net.tcp_connect(String, Int) -> Public(TcpStream) => TcpConnect;
    Net.tcp_read(Public(TcpStream), Int) -> Bytes => TcpRead;
    Net.tcp_write(Public(TcpStream), Bytes) -> Void => TcpWrite;
    Net.tcp_close(Public(TcpStream)) -> Void => TcpClose;
    Net.tcp_close(Public(TcpListener)) -> Void => TcpClose;
    Net.tcp_listen(String, Int) -> Public(TcpListener) => TcpListen;
    Net.tcp_accept(Public(TcpListener)) -> Public(TcpStream) => TcpAccept;
    Net.tcp_local_port(Public(TcpListener)) -> Int => TcpLocalPort;
    Net.udp_bind(String, Int) -> Public(UdpSocket) => UdpBind;
    Net.udp_local_port(Public(UdpSocket)) -> Int => UdpLocalPort;
    Net.udp_send(Public(UdpSocket), String, Int, Bytes) -> Void => UdpSend;
    Net.udp_recv(Public(UdpSocket)) -> Public(Datagram) => UdpRecv;
    Net.udp_close(Public(UdpSocket)) -> Void => UdpClose;
}
