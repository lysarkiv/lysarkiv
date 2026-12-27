use slint::ComponentHandle;

use super::library::Context;
use super::{CommandSpec, ParamKind, ParamSpec, Registry};
use crate::CatalogSidecarState;

pub(super) fn register(registry: &Registry, context: &Context) {
    registry.register(
        CommandSpec::new(
            "library.sidecars.settings",
            "Sidecar Settings",
            "Change how this archive saves metadata to XMP sidecars. Other archives are not changed.",
        )
        .param(ParamSpec::optional("auto_write", ParamKind::Bool, "Save metadata edits automatically."))
        .param(ParamSpec::optional("merge_changed", ParamKind::Bool, "Merge into sidecars that changed after they were read."))
        .param(ParamSpec::optional("merge_existing", ParamKind::Bool, "Merge sidecars created by other apps, with a one-time backup.")),
        context.when(|app| app.global::<CatalogSidecarState>().get_available()),
        context.run(|_, library, _, params| {
            let mut library = library.borrow_mut();
            let mut settings = library.sidecar_settings()?;
            if let Some(value) = params.bool("auto_write") {
                settings.auto_write = value;
            }
            if let Some(value) = params.bool("merge_changed") {
                settings.merge_changed = value;
            }
            if let Some(value) = params.bool("merge_existing") {
                settings.merge_existing = value;
            }
            library.set_sidecar_settings(settings)
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.sidecars.save",
            "Save to Sidecars",
            "Save archive metadata to XMP sidecars now, even with automatic saving off.",
        )
        .menu("Archive")
        .param(ParamSpec::optional(
            "selection",
            ParamKind::Bool,
            "Only save the selected photos. Omit to save the whole archive.",
        )),
        context.when(|app| {
            let state = app.global::<CatalogSidecarState>();
            state.get_available() && !state.get_busy()
        }),
        context.run(|_, library, _, params| {
            library
                .borrow_mut()
                .save_sidecars(params.bool("selection") == Some(true))
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.sidecars.merge_conflicts",
            "Merge Archive Values",
            "Resolve the reported sidecar conflicts using archive values. Skip a sidecar if it has changed again.",
        ),
        context.when(|app| {
            let state = app.global::<CatalogSidecarState>();
            state.get_has_conflicts() && !state.get_busy()
        }),
        context.run(|_, library, _, _| library.borrow_mut().merge_sidecar_conflicts()),
    );
}
