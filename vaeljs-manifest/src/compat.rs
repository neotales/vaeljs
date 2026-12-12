//! Runtime compatibility choices. Resolution does not read process state.

use serde_json::Value;

use crate::Error;

/// Optional compatibility settings; absence inherits from the next source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Compat {
    /// Install Node globals in addition to Web globals.
    pub node_globals: Option<bool>,
    /// Enable the Node compatibility layer and Web globals.
    pub node_compat: Option<bool>,
    /// Permit CommonJS from npm packages, not from arbitrary local files.
    pub npm_cjs: Option<bool>,
}

impl Compat {
    /// Overlay each specified member or CLI setting on its inherited setting.
    pub fn overlay(self, overrides: Self) -> Self {
        Self {
            node_globals: overrides.node_globals.or(self.node_globals),
            node_compat: overrides.node_compat.or(self.node_compat),
            npm_cjs: overrides.npm_cjs.or(self.npm_cjs),
        }
    }

    /// Resolve effective settings from this entry's manifest, parsed env, CLI
    /// overrides, and build capabilities. Pass only explicit CLI choices.
    pub fn resolve(
        self,
        cli: Self,
        env_node_globals: Option<bool>,
        available: CompatCapabilities,
    ) -> Result<EffectiveCompat, CompatError> {
        let settings = self
            .overlay(Self {
                node_globals: env_node_globals,
                ..Self::default()
            })
            .overlay(cli);
        let requested_compat = settings.node_compat.unwrap_or(true);
        if !requested_compat && cli.node_globals == Some(true) {
            return Err(CompatError::GlobalsWithoutCompat);
        }
        let node_globals = requested_compat && settings.node_globals.unwrap_or(false);
        if node_globals && !available.node_compat {
            return Err(CompatError::GlobalsUnavailable);
        }
        let node_compat = requested_compat && available.node_compat;
        Ok(EffectiveCompat {
            node_globals,
            node_compat,
            npm_cjs: node_compat && available.npm_enabled && settings.npm_cjs.unwrap_or(true),
        })
    }

    pub(crate) fn parse(value: &Value) -> Result<Self, Error> {
        fn invalid(field: &'static str, reason: &str) -> Error {
            Error::InvalidField {
                field,
                reason: reason.to_owned(),
            }
        }

        let object = value
            .as_object()
            .ok_or_else(|| invalid("compat", "expected an object"))?;
        let mut compat = Self::default();
        for (key, value) in object {
            let (field, slot) = match key.as_str() {
                "nodeGlobals" => ("compat.nodeGlobals", &mut compat.node_globals),
                "nodeCompat" => ("compat.nodeCompat", &mut compat.node_compat),
                "npmCjs" => ("compat.npmCjs", &mut compat.npm_cjs),
                _ => return Err(invalid("compat", "unknown configuration key")),
            };
            *slot = Some(
                value
                    .as_bool()
                    .ok_or_else(|| invalid(field, "expected a boolean"))?,
            );
        }
        Ok(compat)
    }
}

/// Capabilities available to this runtime invocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompatCapabilities {
    /// Whether the Node compatibility layer was compiled in.
    pub node_compat: bool,
    /// Whether npm is both compiled in and enabled for this invocation.
    pub npm_enabled: bool,
}

/// Final engine options after compatibility gates have been applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectiveCompat {
    /// Install Node globals.
    pub node_globals: bool,
    /// Enable Node compatibility, including Web globals.
    pub node_compat: bool,
    /// Enable npm CommonJS.
    pub npm_cjs: bool,
}

/// Incompatible explicit choices or an unavailable requested capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CompatError {
    /// An explicit globals flag conflicts with the selected Node compatibility setting.
    #[error("`--node-globals` cannot be used when Node compatibility is disabled")]
    GlobalsWithoutCompat,
    /// Globals were requested but the compatibility feature was not compiled in.
    #[error("Node globals require a build with the `node-compat` feature")]
    GlobalsUnavailable,
}
