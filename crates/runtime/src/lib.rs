mod collections;

use std::io::{self, Write};

#[unsafe(no_mangle)]
pub extern "C" fn xb_print_int(value: i64) {
    println!("{value}");
}

#[unsafe(no_mangle)]
pub extern "C" fn xb_report_integer_overflow() {
    let _ = writeln!(
        io::stderr().lock(),
        "実行時エラー: int の加算がオーバーフローしました"
    );
}
