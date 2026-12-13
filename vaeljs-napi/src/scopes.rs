//! Explicit V8 scopes that can span multiple calls through the C ABI.
use crate::*;
use std::{mem, pin::Pin};

type Normal = v8::HandleScope<'static, ()>;
type Escape = v8::EscapableHandleScope<'static, 'static, ()>;

enum Storage {
    Normal {
        _storage: Pin<Box<v8::ScopeStorage<Normal>>>,
    },
    Escape {
        scope: v8::PinnedRef<'static, Escape>,
        _storage: Pin<Box<v8::ScopeStorage<Escape>>>,
        escaped: bool,
    },
}

#[derive(Default)]
pub(super) struct Scopes {
    stack: Vec<(usize, Storage)>,
    boundary: usize,
    next: usize,
}

impl Scopes {
    pub(super) fn open(env: &mut Env, escapable: bool) -> *mut c_void {
        let storage = if escapable {
            let storage = v8::EscapableHandleScope::new(env.isolate());
            // SAFETY: rusty_v8's scope owns stack metadata, not an isolate
            // reference. The Env stack is torn down before leaving its
            // callback or destroying the isolate.
            let storage: v8::ScopeStorage<Escape> = unsafe { mem::transmute(storage) };
            let mut storage = Box::pin(storage);
            // SAFETY: the pinned allocation does not move and is dropped
            // after `scope`. Its exclusive projection is never reborrowed
            // through the storage while `scope` exists.
            let scope = unsafe {
                mem::transmute::<v8::PinnedRef<'_, Escape>, v8::PinnedRef<'static, Escape>>(
                    storage.as_mut().init(),
                )
            };
            Storage::Escape {
                scope,
                _storage: storage,
                escaped: false,
            }
        } else {
            let storage = v8::HandleScope::new(env.isolate());
            // SAFETY: same invariant as for escapable scope storage above.
            let storage: v8::ScopeStorage<Normal> = unsafe { mem::transmute(storage) };
            let mut storage = Box::pin(storage);
            storage.as_mut().init();
            Storage::Normal { _storage: storage }
        };
        env.scopes.next += 1;
        env.scopes.stack.push((env.scopes.next, storage));
        ptr::without_provenance_mut(env.scopes.next)
    }

    pub(super) fn close(&mut self, token: *mut c_void, escapable: bool) -> napi_status {
        if self.stack.len() <= self.boundary
            || !self.stack.last().is_some_and(|(id, storage)| {
                *id == token.addr() && matches!(storage, Storage::Escape { .. }) == escapable
            })
        {
            return napi_handle_scope_mismatch;
        }
        self.stack.pop();
        napi_ok
    }

    pub(super) fn escape<'s>(
        &mut self,
        token: *mut c_void,
        value: v8::Local<'s, v8::Value>,
    ) -> Result<napi_value<'s>, napi_status> {
        if self.stack.len() <= self.boundary {
            return Err(napi_handle_scope_mismatch);
        }
        match self.stack.last_mut() {
            Some((id, Storage::Escape { scope, escaped, .. })) if *id == token.addr() => {
                if *escaped {
                    return Err(napi_escape_called_twice);
                }
                *escaped = true;
                Ok(scope.escape(value).into())
            }
            _ => Err(napi_handle_scope_mismatch),
        }
    }
}

/// Brackets a call into an addon, protecting explicit scopes opened by a
/// suspended caller from a nested callback.
pub(super) struct CallbackScopes {
    env: *mut Env,
    previous: usize,
}

impl CallbackScopes {
    /// # Safety
    /// `env` is live on the isolate thread and outlives the guard.
    pub(super) unsafe fn begin(env: *mut Env) -> Self {
        // SAFETY: owner thread and Env lifetime are required by the caller.
        let scopes = unsafe { &mut (*env).scopes };
        let previous = mem::replace(&mut scopes.boundary, scopes.stack.len());
        Self { env, previous }
    }

    pub(super) fn balanced(&self) -> bool {
        // SAFETY: same lifetime/thread requirement as `begin`.
        let scopes = unsafe { &(*self.env).scopes };
        scopes.boundary == scopes.stack.len()
    }
}

impl Drop for CallbackScopes {
    fn drop(&mut self) {
        // SAFETY: `begin` requires Env to outlive this owner-thread frame.
        let scopes = unsafe { &mut (*self.env).scopes };
        while scopes.stack.len() > scopes.boundary {
            scopes.stack.pop();
        }
        scopes.boundary = self.previous;
    }
}
