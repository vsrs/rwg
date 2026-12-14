fn main() {
    rwg_example_bytecode::install();
    rwg_example_bytecode::open();
    rwg::run().unwrap();
}
