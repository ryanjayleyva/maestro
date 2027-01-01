// Nothing calls these modules yet, so dead_code would warn on all of it.
#[allow(dead_code)]
mod cli;
#[allow(dead_code)]
mod error;
#[allow(dead_code)]
mod install;
#[allow(dead_code)]
mod report;
#[allow(dead_code)]
mod template;

fn main() {
    println!("Hello, world!");
}
