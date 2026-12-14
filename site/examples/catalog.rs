/// A complete page the launcher and the checks load.
pub struct Checkpoint {
    pub name: &'static str,
    pub title: &'static str,
    pub html: &'static str,
}

pub const CHECKPOINTS: &[Checkpoint] = &[
    Checkpoint {
        name: "porting",
        title: "rwg - task list",
        html: include_str!("checkpoints/porting.html"),
    },
    Checkpoint { name: "quickstart", title: "rwg - first window", html: include_str!("checkpoints/quickstart.html") },
];
