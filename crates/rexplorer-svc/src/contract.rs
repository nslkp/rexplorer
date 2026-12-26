//! What `rexplorer-svc` and the DLLs it loads agree on. The DLLs include this very file, to stay
//! free of any dependency.

/// Exported by each DLL. Installs the hooks and returns one of the codes below. Runs on a thread
/// of its own, outside the loader lock. Its argument points to a [`Symbols`], or is null when the
/// target needs none.
pub const ATTACH: &str = "rexplorer_attach";
/// Exported by each DLL. Removes every hook, after which the DLL can be unloaded, and returns
/// [`DONE`].
pub const DETACH: &str = "rexplorer_detach";

/// Exported by some DLLs. Tells why the last thing refused could not be drawn: zero when nothing
/// was, 1 for a thread that did not hold the lock, or the error of Windows. Meant for the log.
pub const TROUBLE: &str = "rexplorer_trouble";

pub const DONE: u32 = 0;
/// The DLL does not recognize this version of Windows and has changed nothing.
pub const UNSUPPORTED: u32 = 1;
/// Something went wrong and nothing was changed, or some hooks could not be removed.
pub const FAILED: u32 = 2;

/// Functions of `udwm.dll` that `rexplorer-dwm` needs, as named by Microsoft. The last four are
/// data.
pub const DWM_FUNCTIONS: [&str; 22] = [
    // float CTopLevelWindow::GetRadiusFromCornerStyle()
    "?GetRadiusFromCornerStyle@CTopLevelWindow@@AEAAMXZ",
    // D3DCOLORVALUE CTopLevelWindow::GetRoundedBorderColor()
    "?GetRoundedBorderColor@CTopLevelWindow@@AEAA?AU_D3DCOLORVALUE@@XZ",
    // static void CWindowBorder::GetShadowParameters(ShadowStyle, int, float*, float*, float*, float*)
    "?GetShadowParameters@CWindowBorder@@CAXW4ShadowStyle@1@HPEAM111@Z",
    // HRESULT CButton::SetVisualStates(backgrounds, symbols, float opacity)
    "?SetVisualStates@CButton@@QEAAJAEBVCBitmapSourceArray@@0M@Z",
    // HRESULT CTopLevelWindow::UpdateNCAreaButton(ButtonType, int height, int top, int* right)
    "?UpdateNCAreaButton@CTopLevelWindow@@AEAAJW4ButtonType@1@HHPEAH@Z",
    // SYSTEMBACKDROP_TYPE CTopLevelWindow::GetEffectiveSystemBackdropType()
    "?GetEffectiveSystemBackdropType@CTopLevelWindow@@AEBA?AW4SYSTEMBACKDROP_TYPE@@XZ",
    // HRESULT CTopLevelWindow::UpdateSystemBackdropVisual()
    "?UpdateSystemBackdropVisual@CTopLevelWindow@@AEAAJXZ",
    // HRESULT CSystemBackdropVisual::UpdateBrush(bool active, bool transparency, bool contrast, bool dark, bool animate)
    "?UpdateBrush@CSystemBackdropVisual@@QEAAJ_N0000@Z",
    // void CCompositionEffectCache::EnsureEffectsInitialized()
    "?EnsureEffectsInitialized@CCompositionEffectCache@@AEAAXXZ",
    // HRESULT CSystemBackdropVisual::SetState(BackdropState, bool dark, bool animate)
    "?SetState@CSystemBackdropVisual@@AEAAJW4BackdropState@1@_N1@Z",
    // BackgroundType CTopLevelWindow::CalculateBackgroundType()
    "?CalculateBackgroundType@CTopLevelWindow@@AEBA?AW4BackgroundType@1@XZ",
    // static HRESULT CBitmapSource::Create(UINT, UINT, UINT, UINT, const void*, CBitmapSource**)
    "?Create@CBitmapSource@@SAJIIIIPEBXPEAPEAV1@@Z",
    // static HRESULT CBitmapSource::Create(const CBitmapSource*, const RECT&, const MARGINS*, CBitmapSource**)
    "?Create@CBitmapSource@@SAJPEBV1@AEBUtagRECT@@PEBU_MARGINS@@PEAPEAV1@@Z",
    // HRESULT CBitmapSource::Update(IWICBitmap*)
    "?Update@CBitmapSource@@AEAAJPEAUIWICBitmap@@@Z",
    // void CVisual::SetSize(int, int)
    "?SetSize@CVisual@@QEAAXHH@Z",
    // void CTopLevelWindow::OnSystemBackdropUpdated()
    "?OnSystemBackdropUpdated@CTopLevelWindow@@QEAAXXZ",
    // void CTopLevelWindow::OnSettingsUpdated(ULONG changes)
    "?OnSettingsUpdated@CTopLevelWindow@@QEAAXK@Z",
    // HRESULT CWindowList::SettingsChange(const MILCMD_DWM_REDIRECTION_NOTIFYSETTINGSCHANGE*)
    "?SettingsChange@CWindowList@@AEAAJPEBUMILCMD_DWM_REDIRECTION_NOTIFYSETTINGSCHANGE@@@Z",
    // static CBitmapSource* CTopLevelWindow::s_pbsNonClientAtlas
    "?s_pbsNonClientAtlas@CTopLevelWindow@@0PEAVCBitmapSource@@EA",
    // Virtual table of CAcrylicSystemBackdropVisual
    "??_7CAcrylicSystemBackdropVisual@@6B@",
    // static CDesktopManager* CDesktopManager::s_pDesktopManagerInstance
    "?s_pDesktopManagerInstance@CDesktopManager@@0PEAV1@EA",
    // static CDwmCS CDesktopManager::s_csDwmInstance, a CRITICAL_SECTION
    "?s_csDwmInstance@CDesktopManager@@2VCDwmCS@@A",
];

/// Where a `CButton` keeps the part of the window it stands for.
pub const BUTTON_CODE: u32 = 0x80;

/// Where a `CTopLevelWindow` keeps its four `CButton`, and what it knows of its window.
pub const WINDOW_BUTTONS: u32 = 0x1E8;
pub const WINDOW_DATA: u32 = 0x2C8;
/// Where a `CTopLevelWindow` keeps the material behind it.
pub const BACKDROP: u32 = 0x118;
/// Where a `CTopLevelWindow` keeps the width of its invisible sides: left, right, top.
pub const HIDDEN_SIDES: [u32; 3] = [0x26C, 0x270, 0x274];
/// Where a `CSystemBackdropVisual` keeps the `ISpriteVisual` that shows it.
pub const SPRITE: u32 = 0x90;
/// Where `CCompositionEffectCache` keeps the dark and the light brush that blur what is behind.
pub const CLEAR_BRUSHES: [u32; 2] = [0x18, 0x20];
/// Where this knowledge keeps the dpi of the window.
pub const DATA_DPI: u32 = 0x15C;
/// Where it keeps the `CTopLevelWindow` in return. Previews have one of their own.
pub const DATA_WINDOW: u32 = 0x1B8;
/// Where the `CDesktopManager` keeps the `CWindowList`.
pub const WINDOW_LIST: u32 = 0x1A8;
/// Where the message about a change of settings tells what changed.
pub const CHANGES: u32 = 4;

/// Places inside the objects of Windows that `rexplorer-dwm` relies on, and a function known to
/// use each of them. Should one no longer do so, the objects have changed.
pub const DWM_LAYOUT: [(&str, &[u32]); 11] = [
    (
        "?SettingsChange@CWindowList@@AEAAJPEBUMILCMD_DWM_REDIRECTION_NOTIFYSETTINGSCHANGE@@@Z",
        &[CHANGES, DATA_WINDOW],
    ),
    (
        "?DwmEventThreadProc@CDesktopManager@@CAKPEAX@Z",
        &[WINDOW_LIST],
    ),
    (
        "?UpdateNCAreaGeometry@CTopLevelWindow@@AEAAJXZ",
        &HIDDEN_SIDES,
    ),
    (
        "?SetState@CSystemBackdropVisual@@AEAAJW4BackdropState@1@_N1@Z",
        &[SPRITE],
    ),
    (
        "?UpdateSystemBackdropVisual@CTopLevelWindow@@AEAAJXZ",
        &[BACKDROP],
    ),
    (
        "?GetDarkThemeDesktopAcrylicBrush@CCompositionEffectCache@@QEAAPEAUICompositionBrush@Composition@UI@Windows@@XZ",
        &[CLEAR_BRUSHES[0]],
    ),
    (
        "?GetLightThemeDesktopAcrylicBrush@CCompositionEffectCache@@QEAAPEAUICompositionBrush@Composition@UI@Windows@@XZ",
        &[CLEAR_BRUSHES[1]],
    ),
    (
        "?EnsureNonClientAreaButton@CTopLevelWindow@@AEAAJW4ButtonType@1@@Z",
        &[BUTTON_CODE, WINDOW_BUTTONS],
    ),
    (
        "?GetDpiAdjustedFloatCornerRadius@CTopLevelWindow@@QEAAMXZ",
        &[WINDOW_DATA, DATA_DPI],
    ),
    // The two lists of pictures of a button: address, then count 0x18 bytes further.
    (
        "?DrawStateW@CButton@@AEAAXPEAVCAtlasButton@@W4ButtonStates@1@@Z",
        &[0x108, 0x120, 0x128, 0x140],
    ),
    // Surface, width, height and bitmap of a picture.
    (
        "?Update@CBitmapSource@@AEAAJPEAUIWICBitmap@@@Z",
        &[0x10, 0x18, 0x1C, 0x60],
    ),
];

/// Where these functions are, for one exact build of `udwm.dll`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Symbols {
    /// Identity of the build: the `GUID` then the age written in its debug directory.
    pub build: [u8; 20],
    /// Distance from the start of the module, in the order of [`DWM_FUNCTIONS`].
    pub offsets: [u32; DWM_FUNCTIONS.len()],
}
