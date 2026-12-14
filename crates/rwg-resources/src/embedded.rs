use crate::Response;

/// A compile-time included JS resource, with its source/bytecode representation.
#[derive(Clone, Copy)]
pub struct JsAsset {
    bytes: &'static [u8],
    mime: &'static str,
}
impl JsAsset {
    pub const fn source(source: &'static str) -> Self {
        Self {
            bytes: source.as_bytes(),
            mime: "text/javascript",
        }
    }
    pub const fn script_bytecode(bytes: &'static [u8]) -> Self {
        Self {
            bytes,
            mime: crate::SCRIPT_BYTECODE_MIME,
        }
    }
    pub const fn module_bytecode(bytes: &'static [u8]) -> Self {
        Self {
            bytes,
            mime: crate::MODULE_BYTECODE_MIME,
        }
    }
    pub fn into_response(self) -> Response {
        Response::new(self.bytes, Some(self.mime.into()))
    }
}

/// Adapt a RustEmbed bundle to app:// resources. Compilation metadata only
/// selects content types; compatibility is checked by the script engine.
#[cfg(feature = "rust-embed")]
pub struct RustEmbedAssets<T> {
    types: &'static [(&'static str, &'static str)],
    marker: std::marker::PhantomData<fn() -> T>,
}
#[cfg(feature = "rust-embed")]
impl<T: rust_embed::RustEmbed> Default for RustEmbedAssets<T> {
    fn default() -> Self {
        Self::new()
    }
}
#[cfg(feature = "rust-embed")]
impl<T: rust_embed::RustEmbed> RustEmbedAssets<T> {
    pub const fn new() -> Self {
        Self::with_types(&[])
    }
    /// Sorted path/content-type entries emitted by Assets::prepare.
    pub const fn with_types(types: &'static [(&'static str, &'static str)]) -> Self {
        Self {
            types,
            marker: std::marker::PhantomData,
        }
    }
}
#[cfg(feature = "rust-embed")]
impl<T: rust_embed::RustEmbed> crate::AppAssets for RustEmbedAssets<T> {
    fn get(&self, path: &str) -> Option<Response> {
        let file = T::get(path)?;
        let mime = self
            .types
            .binary_search_by_key(&path, |(name, _)| *name)
            .ok()
            .map(|index| self.types[index].1.to_string())
            .unwrap_or_else(|| {
                mime_guess::from_path(path)
                    .first_or_octet_stream()
                    .to_string()
            });
        Some(Response::new(file.data.into_owned(), Some(mime)))
    }
}
