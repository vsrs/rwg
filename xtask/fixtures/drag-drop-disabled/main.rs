// Share the window and page without pulling in the example's default features.
#[path = "../../../examples/drag-drop/src/lib.rs"]
mod receiver;

fn main() {
    receiver::open();
    rwg::run().expect("run drag-drop-disabled");
}
