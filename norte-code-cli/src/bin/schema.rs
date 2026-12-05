//! Prints the configuration schema as JSON.

fn main() {
    match norte_code_protocol::config::schema_json() {
        Ok(json) => println!("{json}"),
        Err(error) => {
            eprintln!("could not serialize the schema: {error}");
            std::process::exit(1);
        }
    }
}
