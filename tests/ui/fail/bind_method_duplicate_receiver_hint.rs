use qubit_reflect::bind_method;

struct Target;

impl Target {
    fn call(_: &Self) {}
}

fn main() {
    let _ = bind_method!(
        Target::call as fn(&Target),
        receiver = first,
        receiver = associated
    );
}
