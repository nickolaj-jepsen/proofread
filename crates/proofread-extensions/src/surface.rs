use gpui_shell::{
    COMPONENT_REGISTRY_API_VERSION, ComponentRegistry, FrozenComponentRegistry, RegistryError,
};

use crate::NATIVE_MODULE;

pub(crate) fn registry() -> Result<FrozenComponentRegistry, RegistryError> {
    let mut registry = ComponentRegistry::new(COMPONENT_REGISTRY_API_VERSION, NATIVE_MODULE)?;
    crate::forge_surface::register(&mut registry)?;
    crate::group_surface::register(&mut registry)?;
    crate::handoff_surface::register(&mut registry)?;
    crate::filter_surface::register(&mut registry)?;
    crate::action_surface::register(&mut registry)?;
    crate::analyzer_surface::register(&mut registry)?;
    registry.freeze()
}
