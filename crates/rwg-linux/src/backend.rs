use std::cell::Cell;

/// Connection order for the next event loop on this thread.
/// Ordered preferences skip backends omitted at build time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BackendPreference {
    /// The default order is X11 followed by Wayland.
    #[default]
    Auto,
    X11First,
    WaylandFirst,
    /// Fail if X11 is unavailable or disabled.
    X11Only,
    /// Fail if Wayland is unavailable or disabled.
    WaylandOnly,
}

thread_local! {
    static PREFERENCE: Cell<BackendPreference> = const { Cell::new(BackendPreference::Auto) };
}

/// Set the preference before calling [run]. RWG_BACKEND takes precedence.
/// Use `auto`, `x11,wayland`, `wayland,x11`, or a single name for strict mode.
pub fn set_backend_preference(preference: BackendPreference) {
    PREFERENCE.set(preference);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backend {
    X11,
    Wayland,
}

impl BackendPreference {
    fn resolve(value: Option<&str>) -> Result<Self, String> {
        Ok(match value {
            None => PREFERENCE.get(),
            Some("auto") => Self::Auto,
            Some("x11,wayland") => Self::X11First,
            Some("wayland,x11") => Self::WaylandFirst,
            Some("x11") => Self::X11Only,
            Some("wayland") => Self::WaylandOnly,
            Some(s) => return Err(format!("unknown RWG_BACKEND {s:?}")),
        })
    }

    fn order(self) -> &'static [Backend] {
        use Backend::*;
        match self {
            Self::Auto | Self::X11First => &[X11, Wayland],
            Self::WaylandFirst => &[Wayland, X11],
            Self::X11Only => &[X11],
            Self::WaylandOnly => &[Wayland],
        }
    }

    fn connect<T>(
        self,
        mut try_connect: impl FnMut(Backend) -> Option<Result<T, String>>,
    ) -> Result<T, String> {
        let mut errors = Vec::new();
        for &backend in self.order() {
            match try_connect(backend) {
                Some(Ok(session)) => return Ok(session),
                Some(Err(e)) => errors.push(format!("{backend:?}: {e}")),
                None if self.order().len() == 1 => {
                    return Err(format!("{backend:?} backend disabled at build time"));
                }
                None => {}
            }
        }
        Err(errors.join("; "))
    }
}

enum Session {
    #[cfg(feature = "x11")]
    X11(crate::host::Session),
    #[cfg(feature = "wayland")]
    Wayland(Box<crate::wayland::Session>),
}

/// Connect once, then run until the event loop exits. A failure after the
/// platform takes ownership of documents must never replay them on another host.
pub fn run() -> Result<(), String> {
    let value = match std::env::var("RWG_BACKEND") {
        Ok(s) => Some(s),
        Err(std::env::VarError::NotPresent) => None,
        Err(_) => return Err("invalid RWG_BACKEND encoding".into()),
    };
    let preference = BackendPreference::resolve(value.as_deref())?;
    if !rwg_engine::window::start_loop() {
        return Ok(());
    }
    let session = preference.connect(|backend| match backend {
        #[cfg(feature = "x11")]
        Backend::X11 => Some(crate::host::Session::connect().map(Session::X11)),
        #[cfg(feature = "wayland")]
        Backend::Wayland => Some(
            crate::wayland::Session::connect()
                .map(Box::new)
                .map(Session::Wayland),
        ),
        #[cfg(not(all(feature = "x11", feature = "wayland")))]
        _ => None,
    })?;
    match session {
        #[cfg(feature = "x11")]
        Session::X11(session) => session.run(),
        #[cfg(feature = "wayland")]
        Session::Wayland(session) => session.run(),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Backend::*,
        BackendPreference::{self, *},
        set_backend_preference,
    };

    #[test]
    fn environment_overrides_thread_preference() {
        set_backend_preference(WaylandFirst);
        assert_eq!(
            BackendPreference::resolve(None).unwrap().order(),
            &[Wayland, X11]
        );
        for (value, expected) in [
            ("auto", Auto),
            ("x11", X11Only),
            ("wayland", WaylandOnly),
            ("x11,wayland", X11First),
            ("wayland,x11", WaylandFirst),
        ] {
            assert_eq!(BackendPreference::resolve(Some(value)), Ok(expected));
        }
        assert!(BackendPreference::resolve(Some("x11,invalid")).is_err());
        set_backend_preference(Auto);
    }

    #[test]
    fn stop_at_first_success_and_skip_disabled_backends() {
        let mut attempts = Vec::new();
        assert_eq!(
            Auto.connect(|b| {
                attempts.push(b);
                Some(Ok(b))
            }),
            Ok(X11)
        );
        assert_eq!(attempts, [X11]);
        assert_eq!(
            WaylandFirst.connect(|b| (b == X11).then_some(Ok(b))),
            Ok(X11)
        );
        assert_eq!(
            Auto.connect(|b| (b == Wayland).then_some(Ok(b))),
            Ok(Wayland)
        );
        assert!(
            X11Only
                .connect::<()>(|_| None)
                .unwrap_err()
                .contains("disabled")
        );
    }

    #[test]
    fn fallback_only_for_ordered_preferences() {
        let connect = |b| {
            Some(if b == Wayland {
                Err("EGL".into())
            } else {
                Ok(b)
            })
        };
        assert_eq!(WaylandFirst.connect(connect), Ok(X11));
        assert_eq!(WaylandOnly.connect(connect).unwrap_err(), "Wayland: EGL");
        assert_eq!(
            Auto.connect::<()>(|_| Some(Err("offline".into())))
                .unwrap_err(),
            "X11: offline; Wayland: offline"
        );
    }
}
