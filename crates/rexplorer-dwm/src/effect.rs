//! Description of the effects of Direct2D, in the form that the composition library asks for.

#![allow(clippy::inline_always)] // Written by `implement`.

use std::sync::{Mutex, PoisonError};

use windows::Foundation::IPropertyValue;
use windows::Graphics::Effects::{
    IGraphicsEffect, IGraphicsEffect_Impl, IGraphicsEffectSource, IGraphicsEffectSource_Impl,
};
use windows::Win32::Foundation::{E_INVALIDARG, E_NOTIMPL};
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    GRAPHICS_EFFECT_PROPERTY_MAPPING, IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl,
};
use windows::core::{Error, GUID, HSTRING, IInspectable, Interface, PCWSTR, Result, implement};

/// Describes the effect `id` of Direct2D on `source`: another effect, or the picture behind.
pub fn effect(
    id: GUID,
    properties: Vec<IInspectable>,
    source: &impl Interface,
) -> Result<IGraphicsEffect> {
    Ok(Effect {
        id,
        properties: Shared(properties),
        source: Shared(source.cast()?),
        name: Mutex::default(),
    }
    .into())
}

/// Describes an effect of Direct2D. Windows reads it while making the brush, and keeps none.
#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct Effect {
    id: GUID,
    properties: Shared<Vec<IInspectable>>,
    source: Shared<IGraphicsEffectSource>,
    name: Mutex<HSTRING>,
}

struct Shared<T>(T);

// SAFETY: Only holds property values, which never change, and other effects.
unsafe impl<T> Send for Shared<T> {}
// SAFETY: Same as above.
unsafe impl<T> Sync for Shared<T> {}

impl IGraphicsEffectSource_Impl for Effect_Impl {}

impl IGraphicsEffect_Impl for Effect_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(self
            .name
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone())
    }

    fn SetName(&self, name: &HSTRING) -> Result<()> {
        self.name
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone_from(name);
        Ok(())
    }
}

impl IGraphicsEffectD2D1Interop_Impl for Effect_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(self.id)
    }

    /// Only needed to animate an effect.
    fn GetNamedPropertyMapping(
        &self,
        _name: &PCWSTR,
        _index: *mut u32,
        _mapping: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetPropertyCount(&self) -> Result<u32> {
        u32::try_from(self.properties.0.len()).map_err(|_| E_INVALIDARG.into())
    }

    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        usize::try_from(index)
            .ok()
            .and_then(|index| self.properties.0.get(index))
            .ok_or_else(|| Error::from(E_INVALIDARG))?
            .cast()
    }

    fn GetSource(&self, _index: u32) -> Result<IGraphicsEffectSource> {
        Ok(self.source.0.clone())
    }

    fn GetSourceCount(&self) -> Result<u32> {
        Ok(1)
    }
}
