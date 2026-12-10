use std::fmt;
use std::io::{self, Write};

pub fn eprint_line(args: fmt::Arguments<'_>) {
    // Not the std stderr print macro: it panics (exit 101) when stderr cannot be written.
    let _ = writeln!(io::stderr(), "{args}");
}

pub fn print_line(args: fmt::Arguments<'_>) -> io::Result<()> {
    writeln!(io::stdout(), "{args}")
}
