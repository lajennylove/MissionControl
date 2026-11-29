//! The `mc_*` actions and filters: WordPress's `add_action`, `do_action`, `add_filter` and
//! `apply_filters`, with string names, Rust types and async callbacks.
//!
//! Themes, the SEO code and plugins register callbacks by name on the same [`Hooks`] value the
//! typed registry uses. The behaviour is WordPress's: a lower priority runs first, equal
//! priorities run in registration order, an action's callbacks all run, and a filter passes its
//! value through each callback in turn (`wp-includes/plugin.php`).
//!
//! The shape follows Laravel's event dispatcher and Filament's plugin hooks, where a hook is a
//! named event with a typed payload: a callback is a closure that owns what it needs, and the
//! payload is shared by `Arc` so a callback can hold it across an `.await` (Filament's
//! `FilamentView::registerRenderHook` is the closest match for the head and footer hooks).
//! WordPress passes `$args` positionally and types nothing; here an action gets one payload
//! type and a filter gets its value and one `args` type, both chosen by the code that fires
//! the hook. A callback registered with another type than the hook is fired with is skipped, with
//! a warning, so a payload mismatch never panics a request.
//!
//! Callbacks are async so they can read the database (an SEO title from post meta). They never
//! run under the registry's lock, so a callback may register or run hooks itself.
//!
//! ```
//! use std::sync::Arc;
//! use mission_control_core::hooks::Hooks;
//!
//! # tokio_test_block(async {
//! let hooks = Hooks::new();
//! hooks.mc_add_filter("mc_the_title", |title: String, _: Arc<()>| async move {
//!     title.to_uppercase()
//! }, 10);
//! assert_eq!(hooks.mc_apply_filter("mc_the_title", "hi".to_string(), ()).await, "HI");
//! # });
//! # fn tokio_test_block(f: impl std::future::Future<Output = ()>) {
//! #     tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(f);
//! # }
//! ```

use std::any::{Any, TypeId, type_name};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use super::{Hooks, Owner};

type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;
type ActionCallback<A> = Arc<dyn Fn(Arc<A>) -> BoxFuture<()> + Send + Sync>;
type FilterCallback<V, A> = Arc<dyn Fn(V, Arc<A>) -> BoxFuture<V> + Send + Sync>;

/// Identifies one registered callback, so it can be removed (WordPress removes by the
/// callable; a closure has no name, so the registration gives one).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CallbackId(u64);

struct Entry {
    id: CallbackId,
    priority: i32,
    owner: Owner,
    /// The payload types the callback was registered with, to refuse a mismatch without
    /// downcasting a wrong type.
    types: (TypeId, TypeId),
    callback: Arc<dyn Any + Send + Sync>,
}

#[derive(Default)]
pub(super) struct McRegistry {
    next_id: u64,
    actions: HashMap<Box<str>, Vec<Entry>>,
    filters: HashMap<Box<str>, Vec<Entry>>,
    /// How many times each action ran (`did_action`).
    did: HashMap<Box<str>, u64>,
}

impl McRegistry {
    fn insert(
        &mut self,
        filter: bool,
        name: &str,
        priority: i32,
        owner: Owner,
        types: (TypeId, TypeId),
        callback: Arc<dyn Any + Send + Sync>,
    ) -> CallbackId {
        let id = CallbackId(self.next_id);
        self.next_id += 1;
        let map = if filter {
            &mut self.filters
        } else {
            &mut self.actions
        };
        let entries = map.entry(name.into()).or_default();
        entries.push(Entry {
            id,
            priority,
            owner,
            types,
            callback,
        });
        // Stable: equal priorities keep their registration order.
        entries.sort_by_key(|e| (e.priority, e.id.0));
        id
    }

    pub(super) fn remove_where(&mut self, owned: impl Fn(&Owner) -> bool) {
        for map in [&mut self.actions, &mut self.filters] {
            for entries in map.values_mut() {
                entries.retain(|e| !owned(&e.owner));
            }
            map.retain(|_, entries| !entries.is_empty());
        }
    }
}

fn snapshot(
    map: &HashMap<Box<str>, Vec<Entry>>,
    name: &str,
    types: (TypeId, TypeId),
) -> Vec<(Arc<dyn Any + Send + Sync>, bool)> {
    map.get(name)
        .map(|entries| {
            entries
                .iter()
                .map(|e| (Arc::clone(&e.callback), e.types == types))
                .collect()
        })
        .unwrap_or_default()
}

impl Hooks {
    /// Registers an async callback on the action `name` (WordPress's `add_action`). Lower
    /// `priority` runs first; the default is [`DEFAULT_PRIORITY`](super::DEFAULT_PRIORITY).
    /// The callback gets the payload the firing code passes to
    /// [`mc_do_action`](Self::mc_do_action). The owner is [`Owner::Core`]; use
    /// [`mc_add_action_as`](Self::mc_add_action_as) for a theme or plugin.
    pub fn mc_add_action<A, F, Fut>(&self, name: &str, callback: F, priority: i32) -> CallbackId
    where
        A: Send + Sync + 'static,
        F: Fn(Arc<A>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.mc_add_action_as(Owner::Core, name, callback, priority)
    }

    /// [`mc_add_action`](Self::mc_add_action) for `owner`, so deactivating a theme or plugin
    /// removes the callback ([`remove_owner`](Self::remove_owner)).
    pub fn mc_add_action_as<A, F, Fut>(
        &self,
        owner: Owner,
        name: &str,
        callback: F,
        priority: i32,
    ) -> CallbackId
    where
        A: Send + Sync + 'static,
        F: Fn(Arc<A>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let callback: ActionCallback<A> = Arc::new(move |args| Box::pin(callback(args)));
        self.mc_write().insert(
            false,
            name,
            priority,
            owner,
            (TypeId::of::<A>(), TypeId::of::<()>()),
            Arc::new(callback),
        )
    }

    /// Runs the callbacks of the action `name`, in priority order (WordPress's `do_action`).
    /// An action nobody hooked does nothing.
    pub async fn mc_do_action<A: Send + Sync + 'static>(&self, name: &str, args: A) {
        let types = (TypeId::of::<A>(), TypeId::of::<()>());
        let callbacks = {
            let mut reg = self.mc_write();
            *reg.did.entry(name.into()).or_default() += 1;
            snapshot(&reg.actions, name, types)
        };
        let args = Arc::new(args);
        for (callback, fits) in callbacks {
            match callback.downcast_ref::<ActionCallback<A>>() {
                Some(f) if fits => f(Arc::clone(&args)).await,
                _ => mismatch(name, type_name::<A>()),
            }
        }
    }

    /// Registers an async callback on the filter `name` (WordPress's `add_filter`). The
    /// callback gets the value and the `args` the firing code passes to
    /// [`mc_apply_filter`](Self::mc_apply_filter) (`()` when there are none), and returns the
    /// new value. The owner is [`Owner::Core`]; see
    /// [`mc_add_filter_as`](Self::mc_add_filter_as).
    pub fn mc_add_filter<V, A, F, Fut>(&self, name: &str, callback: F, priority: i32) -> CallbackId
    where
        V: Send + 'static,
        A: Send + Sync + 'static,
        F: Fn(V, Arc<A>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = V> + Send + 'static,
    {
        self.mc_add_filter_as(Owner::Core, name, callback, priority)
    }

    /// [`mc_add_filter`](Self::mc_add_filter) for `owner`.
    pub fn mc_add_filter_as<V, A, F, Fut>(
        &self,
        owner: Owner,
        name: &str,
        callback: F,
        priority: i32,
    ) -> CallbackId
    where
        V: Send + 'static,
        A: Send + Sync + 'static,
        F: Fn(V, Arc<A>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = V> + Send + 'static,
    {
        let callback: FilterCallback<V, A> =
            Arc::new(move |value, args| Box::pin(callback(value, args)));
        self.mc_write().insert(
            true,
            name,
            priority,
            owner,
            (TypeId::of::<V>(), TypeId::of::<A>()),
            Arc::new(callback),
        )
    }

    /// Passes `value` through the callbacks of the filter `name`, in priority order
    /// (WordPress's `apply_filters`), and returns the result. A filter nobody hooked returns
    /// the value unchanged.
    pub async fn mc_apply_filter<V, A>(&self, name: &str, value: V, args: A) -> V
    where
        V: Send + 'static,
        A: Send + Sync + 'static,
    {
        let types = (TypeId::of::<V>(), TypeId::of::<A>());
        let callbacks = snapshot(&self.mc_read().filters, name, types);
        let args = Arc::new(args);
        let mut value = value;
        for (callback, fits) in callbacks {
            match callback.downcast_ref::<FilterCallback<V, A>>() {
                Some(f) if fits => value = f(value, Arc::clone(&args)).await,
                _ => mismatch(name, type_name::<V>()),
            }
        }
        value
    }

    /// Removes one action callback by the id its registration returned (`remove_action`).
    /// True when it was there.
    pub fn mc_remove_action(&self, name: &str, id: CallbackId) -> bool {
        remove(&mut self.mc_write().actions, name, id)
    }

    /// Removes one filter callback by its id (`remove_filter`). True when it was there.
    pub fn mc_remove_filter(&self, name: &str, id: CallbackId) -> bool {
        remove(&mut self.mc_write().filters, name, id)
    }

    /// Whether the action has a callback (`has_action`).
    pub fn mc_has_action(&self, name: &str) -> bool {
        self.mc_read()
            .actions
            .get(name)
            .is_some_and(|e| !e.is_empty())
    }

    /// Whether the filter has a callback (`has_filter`).
    pub fn mc_has_filter(&self, name: &str) -> bool {
        self.mc_read()
            .filters
            .get(name)
            .is_some_and(|e| !e.is_empty())
    }

    /// How many times the action has run (`did_action`).
    pub fn mc_did_action(&self, name: &str) -> u64 {
        self.mc_read().did.get(name).copied().unwrap_or(0)
    }
}

fn remove(map: &mut HashMap<Box<str>, Vec<Entry>>, name: &str, id: CallbackId) -> bool {
    let Some(entries) = map.get_mut(name) else {
        return false;
    };
    let before = entries.len();
    entries.retain(|e| e.id != id);
    let removed = entries.len() != before;
    if entries.is_empty() {
        map.remove(name);
    }
    removed
}

/// A callback and its hook were typed differently: skipped, with a warning.
fn mismatch(name: &str, expected: &str) {
    log::warn!(
        "a callback on the hook `{name}` was registered with other payload types than the \
         `{expected}` the hook was fired with; it was skipped"
    );
}
