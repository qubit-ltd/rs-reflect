use qubit_reflect::bind_method;

struct Target {
    value: usize,
}

impl Target {
    fn ambiguous<'a>(&'a mut self, other: &'a mut usize) -> &'a mut usize {
        if self.value == 0 { other } else { &mut self.value }
    }
}

fn main() {
    let _ = bind_method!(
        Target::ambiguous as for<'a> fn(&'a mut Target, &'a mut usize) -> &'a mut usize
    );
}
