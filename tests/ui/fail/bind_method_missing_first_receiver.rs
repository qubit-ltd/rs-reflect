use qubit_reflect::bind_method;

struct Target;

impl Target {
    fn call() {}
}

fn main() {
    let _ = bind_method!(Target::call as fn(), receiver = first);
}
