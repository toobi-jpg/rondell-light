// Glass shapes drawn by Windows.UI.Composition in the settings' theme (pure::Theme); all their animations run on the
// compositor.
use std::cell::{Cell, RefCell};
use std::sync::{
    atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed},
    Arc, Mutex, Weak,
};
use windows::{
    core::{h, implement, w, Interface, Result, GUID, HSTRING, PCWSTR},
    Foundation::{IPropertyValue, PropertyValue, Size, TimeSpan, TypedEventHandler},
    Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat},
    Graphics::Effects::{IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectSource_Impl, IGraphicsEffect_Impl},
    Graphics::{IGeometrySource2D, IGeometrySource2D_Impl},
    System::{DispatcherQueue, DispatcherQueueController, DispatcherQueueHandler},
    Win32::{
        Foundation::{CloseHandle, E_INVALIDARG, E_NOTIMPL, HANDLE, HINSTANCE, HMODULE, HWND, INVALID_HANDLE_VALUE, LPARAM, LRESULT, POINT, WPARAM},
        Graphics::{
            Direct2D::{
                Common::{D2D1_COLOR_F, D2D1_COMPOSITE_MODE_SOURCE_OVER, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D_RECT_F},
                D2D1CreateDevice, D2D1CreateFactory, ID2D1DeviceContext, ID2D1Effect, ID2D1Factory, ID2D1Geometry, ID2D1Image, D2D1_ANTIALIAS_MODE_ALIASED,
                D2D1_CREATION_PROPERTIES, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_INTERPOLATION_MODE_LINEAR,
                D2D1_PROPERTY_TYPE, D2D1_PROPERTY_TYPE_ENUM, D2D1_PROPERTY_TYPE_FLOAT, D2D1_ROUNDED_RECT, D2D1_THREADING_MODE_MULTI_THREADED,
            },
            Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
            Direct3D11::{D3D11CreateDevice, ID3D11Device, ID3D11Device4, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION},
            Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE},
            Dxgi::{IDXGIDevice, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET},
        },
        System::{
            LibraryLoader::GetModuleHandleW,
            Threading::{CreateEventW, RegisterWaitForSingleObject, UnregisterWaitEx, INFINITE, WT_EXECUTEONLYONCE},
            WinRT::{
                Composition::{ICompositionDrawingSurfaceInterop, ICompositorDesktopInterop, ICompositorInterop},
                CreateDispatcherQueueController, DispatcherQueueOptions,
                Graphics::Direct2D::{
                    IGeometrySource2DInterop, IGeometrySource2DInterop_Impl, IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl,
                    GRAPHICS_EFFECT_PROPERTY_MAPPING,
                },
                DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT,
            },
        },
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, RegisterClassW, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
            WS_EX_TRANSPARENT, WS_POPUP,
        },
    },
    UI::{
        Color,
        Composition::{
            CompositionBatchTypes, CompositionBrush, CompositionColorBrush, CompositionDrawingSurface, CompositionEasingFunction, CompositionEffectFactory,
            CompositionEffectSourceParameter, CompositionEllipseGeometry, CompositionGeometricClip, CompositionGeometry, CompositionGraphicsDevice,
            CompositionMappingMode, CompositionNineGridBrush, CompositionObject, CompositionPath, CompositionRoundedRectangleGeometry, CompositionSpriteShape,
            CompositionStretch, CompositionStrokeCap, CompositionStrokeLineJoin, CompositionSurfaceBrush, Compositor, ContainerVisual,
            Desktop::DesktopWindowTarget, LayerVisual, ShapeVisual, SpriteVisual, Visual,
        },
    },
};
use windows_numerics::{Matrix3x2, Matrix4x4, Vector2, Vector3};

use crate::pure::{shadow_way, spring_keys, BoxAnim, Glass, GlassParts, ShadowWay, Surface, Theme, BOX_DRAW_EASE, BOX_DRAW_MS, BOX_FADE_MS};

// The theme's drop shadow, as CSS's 0 10px 30px (logical px): moved down, blurred by this standard deviation
const SHADOW_Y: f32 = 10.0;
const SHADOW_BLUR: f32 = 15.0;
// Room around a shape's glass for its outline to stretch into (Comp::outline), logical px
const STRETCH_ROOM: f32 = 16.0;
// A sphere ring's ghost disc: white at this alpha inside and on its dashed hairline
const GHOST_FILL: f32 = 0.04;
const GHOST_LINE: f32 = 0.28;
const GHOST_CLEAR: Color = Color { A: 0, R: 255, G: 255, B: 255 };

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl R {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn centered(cx: f32, cy: f32, w: f32, h: f32) -> Self {
        Self { x: cx - w / 2.0, y: cy - h / 2.0, w, h }
    }
    pub fn cx(&self) -> f32 {
        self.x + self.w / 2.0
    }
    pub fn cy(&self) -> f32 {
        self.y + self.h / 2.0
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
    pub fn union(&self, o: &R) -> R {
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        R { x, y, w: (self.x + self.w).max(o.x + o.w) - x, h: (self.y + self.h).max(o.y + o.h) - y }
    }
}

// A surface in the theme's glass: under a shadow, clipped to the rounded rect, the desktop (blurred, saturated), the
// tint, the sheen, a 1 px border and the rim light. The sheen, the rim and the shadow are left out when they can't be
// made (rondell.log says so once). The backdrop and the tint reach STRETCH_ROOM past the shape, so its outline can be
// pulled out of the rounded rect (Comp::outline) and still be glass.
pub struct Shape {
    pub visual: ContainerVisual,
    lean: ContainerVisual, // the glass and its shadow inside the visual, moved by Comp::lean
    kind: Cell<Surface>,
    scale: f32,
    backdrop: SpriteVisual,
    tint: CompositionColorBrush,
    border: CompositionColorBrush,
    outline: ShapeVisual, // the border's
    sheen: Option<SpriteVisual>,
    rim: Option<(ShapeVisual, CompositionSpriteShape)>,
    shadow: RefCell<Option<(LayerVisual, CompositionSpriteShape, CompositionRoundedRectangleGeometry)>>, // made once the theme has one
    baked: RefCell<Option<Baked>>, // a pill's too, shown at rest instead (pure::shadow_way)
    switch: Arc<Switch>,
    size: Cell<(f32, f32)>, // the size rect, spring, … last sent it to: a baked shadow's image is that size's
    radius: Cell<f32>,      // max_radius's
    clip: CompositionRoundedRectangleGeometry,
    clipper: CompositionGeometricClip,
    edge: CompositionRoundedRectangleGeometry,
    stroke: CompositionSpriteShape,
    bent: Cell<bool>,          // its outline is a path (Comp::outline)
    look: Cell<Option<Theme>>, // a named look of its own (Comp::wear), else the settings theme
}

// A pill's shadow as an image Comp::bake drew (key: what for), under a nine-grid that stretches only its straight
// middle, in a sprite where Comp::shadow's layer goes
struct Baked {
    sprite: SpriteVisual,
    image: CompositionSurfaceBrush,
    grid: CompositionNineGridBrush,
    key: Cell<[f32; 5]>,
    pad: f32,
}

// A pill's switch between its baked and live shadow, shared with its size animations' ends (Comp::sized, on the UI
// thread) and with Comp (a lost device): the newest animation, whether one runs, its baked image lost, and the two to
// swap back to baked when the newest ends (None: it stays as it is)
#[derive(Default)]
struct Switch {
    newest: AtomicU32,
    running: AtomicBool,
    lost: AtomicBool,
    back: Mutex<Option<(SpriteVisual, LayerVisual)>>,
}

// A sphere ring's ghost discs (Comp::ghosts)
pub struct Ghosts {
    visual: ShapeVisual,
    discs: Vec<Ghost>,
}

struct Ghost {
    shape: CompositionSpriteShape,
    circle: CompositionEllipseGeometry,
    fill: CompositionColorBrush,
    line: CompositionColorBrush,
}

pub struct Comp {
    queue: DispatcherQueueController,
    c: Compositor,
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    pub hwnd: HWND,
    ease: CompositionEasingFunction,
    smooth: CompositionEasingFunction,
    grow: CompositionEasingFunction,
    fall: CompositionEasingFunction,
    linear: CompositionEasingFunction,
    d2d: RefCell<Option<ID2D1Factory>>, // made for the first outline that isn't a rounded rect
    theme: Cell<Theme>,                 // App::set_theme
    // The effects last built, by what for: the host backdrop's (extra blur, saturation), the shadow's (blur, offset)
    backdrop_fx: RefCell<Option<((f32, f32), CompositionEffectFactory)>>,
    shadow_fx: RefCell<Option<((f32, f32), CompositionEffectFactory)>>,
    warned: RefCell<Vec<&'static str>>,
    parts: Cell<GlassParts>,           // RONDELL_GLASS_OFF (pure::GlassParts)
    solid: Cell<Option<&'static str>>, // why the desktop can't be blurred (win::blur_off): the glass wears Flat (worn_as)
    // Pills' baked shadows: off after a bake fails; the device they're drawn on, made for the first one; the images drawn,
    // by what for (w, h, corner radius, blur, offset in device px); the pills that have one; the devices made, and the
    // one baked on now (0 once Watch saw it go), for Comp::check
    bake: Cell<bool>,
    baker: RefCell<Option<(ID3D11Device, CompositionGraphicsDevice, ID2D1DeviceContext, Option<Watch>)>>,
    baked: RefCell<Vec<([f32; 5], CompositionDrawingSurface)>>,
    bakes: Arc<Mutex<Vec<Weak<Switch>>>>,
    made: Cell<usize>,
    device: Arc<AtomicUsize>,
    #[cfg(test)]
    dressed: Cell<u32>, // glass dressed (dress): a shape's is made once
    #[cfg(test)]
    lose: Cell<bool>, // the next check finds the device lost
}

// A further click-through window with its own shapes (the answer panel lives on its own monitor)
pub struct Layer {
    pub hwnd: HWND,
    _target: DesktopWindowTarget,
    root: ContainerVisual,
}

fn ms(ms: u32) -> TimeSpan {
    TimeSpan { Duration: ms as i64 * 10_000 }
}

impl Comp {
    pub fn new() -> Result<Self> {
        let hwnd = unsafe { create_host_window()? };
        unsafe {
            // Host backdrop = the blurred desktop behind the window; no DWM corners or border. Windows 11 only: Windows 10
            // refuses both (E_INVALIDARG) and has neither
            let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(17), &1u32 as *const u32 as _, 4);
            let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(33), &1u32 as *const u32 as _, 4);
        }
        let queue = unsafe {
            CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_NONE,
            })?
        };
        let c = Compositor::new()?;
        let target = unsafe { c.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(hwnd, true)? };
        let root = c.CreateContainerVisual()?;
        root.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        target.SetRoot(&root)?;
        // Fast start, long soft landing
        let ease = c.CreateCubicBezierEasingFunction(Vector2 { X: 0.16, Y: 1.0 }, Vector2 { X: 0.3, Y: 1.0 })?.cast()?;
        let smooth = c.CreateCubicBezierEasingFunction(Vector2 { X: 0.4, Y: 0.0 }, Vector2 { X: 0.2, Y: 1.0 })?.cast()?;
        let grow = c.CreateCubicBezierEasingFunction(Vector2 { X: 0.25, Y: 0.85 }, Vector2 { X: 0.3, Y: 1.0 })?.cast()?;
        // Slow start, fast end: drawn in
        let fall = c.CreateCubicBezierEasingFunction(Vector2 { X: 0.5, Y: 0.0 }, Vector2 { X: 0.75, Y: 0.0 })?.cast()?;
        let linear = c.CreateLinearEasingFunction()?.cast()?;
        // Read once; an install draws the glass as always
        let off = std::env::var("RONDELL_GLASS_OFF").ok();
        let parts = GlassParts::parse(off.as_deref(), crate::paths::is_install());
        if parts != GlassParts::default() {
            crate::log(&format!("glass: off={}", off.unwrap_or_default()));
        }
        let solid = crate::win::blur_off();
        log_blur(solid);
        Ok(Self {
            queue,
            c,
            _target: target,
            root,
            hwnd,
            ease,
            smooth,
            grow,
            fall,
            linear,
            d2d: RefCell::new(None),
            theme: Cell::new(Theme::default()),
            backdrop_fx: RefCell::new(None),
            shadow_fx: RefCell::new(None),
            warned: RefCell::new(Vec::new()),
            parts: Cell::new(parts),
            solid: Cell::new(solid),
            bake: Cell::new(true),
            baker: RefCell::new(None),
            baked: RefCell::new(Vec::new()),
            bakes: Arc::default(),
            made: Cell::new(0),
            device: Arc::default(),
            #[cfg(test)]
            dressed: Cell::new(0),
            #[cfg(test)]
            lose: Cell::new(false),
        })
    }

    fn parts(&self) -> GlassParts {
        self.parts.get()
    }

    // Asks Windows again whether the desktop can be blurred (transparency effects, battery saver change while Rondell
    // runs): true when that changed, and shapes already shown take it with restyle. Shapes made from now on follow it.
    pub fn refresh_blur(&self) -> bool {
        let now = crate::win::blur_off();
        let changed = self.solid.replace(now) != now;
        if changed {
            log_blur(now);
        }
        changed
    }

    // Why the desktop can't be blurred now (win::blur_off), if it can't
    pub fn no_blur(&self) -> Option<&'static str> {
        self.solid.get()
    }

    // The theme a surface wears: Flat in the theme's own Flat values where the desktop can't be blurred (its backdrop
    // would be black)
    fn worn_as(&self, theme: Theme) -> Theme {
        if self.solid.get().is_some() {
            theme.as_flat()
        } else {
            theme
        }
    }

    // Shapes made from now on (and restyles) follow it
    #[cfg(test)]
    pub(crate) fn set_parts(&self, p: GlassParts) {
        self.parts.set(p);
    }

    pub fn layer(&self) -> Result<Layer> {
        let hwnd = unsafe { create_host_window()? };
        unsafe {
            let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(17), &1u32 as *const u32 as _, 4);
            let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(33), &1u32 as *const u32 as _, 4);
        }
        let target = unsafe { self.c.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(hwnd, true)? };
        let root = self.c.CreateContainerVisual()?;
        root.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        target.SetRoot(&root)?;
        Ok(Layer { hwnd, _target: target, root })
    }

    // `v`: what the expression calls v (a shape's visual, its clip)
    fn expr<P: windows::core::Param<CompositionObject>>(&self, text: &str, v: P, radius: f32) -> Result<windows::UI::Composition::ExpressionAnimation> {
        let e = self.c.CreateExpressionAnimationWithExpression(&HSTRING::from(text))?;
        e.SetReferenceParameter(h!("v"), v)?;
        e.SetScalarParameter(h!("r"), radius)?;
        Ok(e)
    }

    // The settings' theme: true when it changed. Shapes made from now on wear it; restyle() puts it on one already shown.
    pub fn set_theme(&self, theme: Theme) -> bool {
        self.theme.replace(theme) != theme
    }

    // A kind of surface's resting tint in a named look, else the theme (a hovered pill's tint goes back to it)
    pub fn tint_of(&self, kind: Surface, look: Option<Theme>) -> Color {
        color(self.worn_as(look.unwrap_or(self.theme.get())).glass(kind, 1.0).tint)
    }

    // A shape wears a named look (a ring's or a pill's) instead of the theme from now on: it, a bar it becomes
    // (set_kind) and its restyles
    pub fn wear(&self, s: &Shape, look: Theme) -> Result<()> {
        s.look.set(Some(look));
        self.restyle(s)
    }

    // The named look a shape wears, if any
    pub fn worn(&self, s: &Shape) -> Option<Theme> {
        s.look.get()
    }

    // Back to the settings theme (a status pill or bar that is no longer its pill's own)
    pub fn unwear(&self, s: &Shape) -> Result<()> {
        if s.look.take().is_some() {
            self.restyle(s)
        } else {
            Ok(())
        }
    }

    fn theme_of(&self, s: &Shape) -> Theme {
        self.worn_as(s.look.get().unwrap_or(self.theme.get()))
    }

    // A shape in the theme's glass for its kind of surface; `scale`: device px per logical px. Starts invisible
    // (opacity 0) until faded in.
    pub fn shape(&self, r: R, max_radius: f32, kind: Surface, scale: f32) -> Result<Shape> {
        self.shape_in(&self.root, r, max_radius, kind, scale, None)
    }

    // The same, wearing a named look (Some: a ring's or a pill's) from the start: its glass made once, in that look, where
    // shape then wear would dress it twice
    pub fn shape_wearing(&self, r: R, max_radius: f32, kind: Surface, scale: f32, look: Option<Theme>) -> Result<Shape> {
        self.shape_in(&self.root, r, max_radius, kind, scale, look)
    }

    pub fn shape_on(&self, layer: &Layer, r: R, max_radius: f32, kind: Surface, scale: f32) -> Result<Shape> {
        self.shape_in(&layer.root, r, max_radius, kind, scale, None)
    }

    // The shape becomes another kind of surface (a pill grows into the prompt bar, the answer panel turns light): its
    // tint glides there over `dur` ms, its border changes at once, back to the hairline (the rest of the glass is the
    // same for every kind, but a baked shadow, a pill's only)
    pub fn set_kind(&self, s: &Shape, kind: Surface, dur: u32) -> Result<()> {
        s.kind.set(kind);
        let g = self.theme_of(s).glass(kind, s.scale);
        s.border.StopAnimation(h!("Color"))?;
        s.border.SetColor(color(g.border))?;
        let _ = self.edge_width(s, 1.0, 0);
        self.shade(s, &g)?;
        self.tint(s, color(g.tint), dur)
    }

    // The theme changed: a shape already shown takes it
    pub fn restyle(&self, s: &Shape) -> Result<()> {
        let g = self.theme_of(s).glass(s.kind.get(), s.scale);
        s.tint.StopAnimation(h!("Color"))?;
        s.tint.SetColor(color(g.tint))?;
        s.border.StopAnimation(h!("Color"))?;
        s.border.SetColor(color(g.border))?;
        self.dress(s, &g)
    }

    // The blurred desktop behind the window; with `extra` > 0 blurred further, and with `sat` other than 1 saturated, by
    // effects on it. What the compositor won't make is left out (the saturation, then the extra blur).
    fn backdrop(&self, extra: f32, sat: f32) -> Result<CompositionBrush> {
        let host = self.c.CreateHostBackdropBrush()?;
        let on = |extra: f32, sat: f32| -> Result<CompositionBrush> {
            let brush = self.backdrop_fx(extra, sat)?.CreateBrush()?;
            brush.SetSourceParameter(h!("backdrop"), &host)?;
            brush.cast()
        };
        let extra = if extra >= 0.5 { extra } else { 0.0 };
        if (sat - 1.0).abs() >= 0.005 {
            match on(extra, sat) {
                Ok(b) => return Ok(b),
                Err(e) => self.warn("saturation", &e),
            }
        }
        if extra > 0.0 {
            match on(extra, 1.0) {
                Ok(b) => return Ok(b),
                Err(e) => self.warn("blur", &e),
            }
        }
        host.cast()
    }

    fn backdrop_fx(&self, extra: f32, sat: f32) -> Result<CompositionEffectFactory> {
        let mut fx = self.backdrop_fx.borrow_mut();
        if let Some((_, f)) = fx.as_ref().filter(|(k, _)| *k == (extra, sat)) {
            return Ok(f.clone());
        }
        let mut effect: IGraphicsEffectSource = CompositionEffectSourceParameter::Create(h!("backdrop"))?.cast()?;
        if extra > 0.0 {
            effect = Fx::blur(extra, true, effect)?;
        }
        if (sat - 1.0).abs() >= 0.005 {
            // D2D1_SATURATION_PROP_SATURATION
            effect = Fx { id: CLSID_D2D1_SATURATION, props: vec![single(sat)?], sources: vec![effect] }.into();
        }
        let f = self.c.CreateEffectFactory(&effect.cast::<IGraphicsEffect>()?)?;
        *fx = Some(((extra, sat), f.clone()));
        Ok(f)
    }

    fn shape_in(&self, root: &ContainerVisual, r: R, max_radius: f32, kind: Surface, scale: f32, look: Option<Theme>) -> Result<Shape> {
        let c = &self.c;
        let g = self.worn_as(look.unwrap_or(self.theme.get())).glass(kind, scale);
        let one = Vector2 { X: 1.0, Y: 1.0 };
        let v = c.CreateContainerVisual()?;
        v.SetOffset(Vector3 { X: r.x, Y: r.y, Z: 0.0 })?;
        v.SetSize(Vector2 { X: r.w, Y: r.h })?;
        v.SetOpacity(0.0)?;
        v.StartAnimation(h!("CenterPoint"), &self.expr("Vector3(v.Size.X / 2, v.Size.Y / 2, 0)", &v, max_radius)?)?;

        // The glass is clipped to the rounded rect; the shadow under it isn't
        let body = c.CreateContainerVisual()?;
        body.SetRelativeSizeAdjustment(one)?;
        let clip = c.CreateRoundedRectangleGeometry()?;
        clip.StartAnimation(h!("Size"), &self.expr("v.Size", &v, max_radius)?)?;
        let clipper = c.CreateGeometricClipWithGeometry(&clip)?;
        body.SetClip(&clipper)?;

        let room = STRETCH_ROOM * scale;
        let backdrop = c.CreateSpriteVisual()?;
        self.roomy(&backdrop.cast()?, &v, room)?;
        let tint = c.CreateColorBrushWithColor(color(g.tint))?;
        let tinted = c.CreateSpriteVisual()?;
        self.roomy(&tinted.cast()?, &v, room)?;
        tinted.SetBrush(&tint)?;
        let parts = self.parts();
        if parts.off("tint") {
            tinted.SetIsVisible(false)?;
        }

        // 1 px outline just inside the edge
        let edge = c.CreateRoundedRectangleGeometry()?;
        edge.SetOffset(Vector2 { X: 0.5, Y: 0.5 })?;
        edge.StartAnimation(h!("Size"), &self.expr("v.Size - Vector2(1, 1)", &v, max_radius)?)?;
        let border = c.CreateColorBrushWithColor(color(g.border))?;
        let stroke = c.CreateSpriteShapeWithGeometry(&edge)?;
        stroke.SetStrokeBrush(&border)?;
        stroke.SetStrokeThickness(1.0)?;
        stroke.SetOffset(Vector2 { X: room, Y: room })?;
        let outline = c.CreateShapeVisual()?;
        self.roomy(&outline.cast()?, &v, room)?;
        outline.Shapes()?.Append(&stroke)?;

        let sheen = if parts.off("sheen") { None } else { self.sheen(&v).map_err(|e| self.warn("sheen", &e)).ok() };
        let rim = if parts.off("rim") { None } else { self.rim(&edge, &v, room).map_err(|e| self.warn("rim light", &e)).ok() };
        let children = body.Children()?;
        children.InsertAtTop(&backdrop)?;
        children.InsertAtTop(&tinted)?;
        if let Some(s) = &sheen {
            children.InsertAtTop(s)?;
        }
        children.InsertAtTop(&outline)?;
        if let Some((r, _)) = &rim {
            children.InsertAtTop(r)?;
        }
        let lean = c.CreateContainerVisual()?;
        lean.SetRelativeSizeAdjustment(one)?;
        lean.Children()?.InsertAtTop(&body)?;
        v.Children()?.InsertAtTop(&lean)?;
        root.Children()?.InsertAtTop(&v)?;
        let shape = Shape {
            visual: v,
            lean,
            kind: Cell::new(kind),
            scale,
            backdrop,
            tint,
            border,
            outline,
            sheen,
            rim,
            shadow: RefCell::new(None),
            baked: RefCell::new(None),
            switch: Arc::default(),
            size: Cell::new((r.w, r.h)),
            radius: Cell::new(max_radius),
            clip,
            clipper,
            edge,
            stroke,
            bent: Cell::new(false),
            look: Cell::new(look),
        };
        self.max_radius(&shape, max_radius)?;
        self.dress(&shape, &g)?;
        Ok(shape)
    }

    // The parts of the glass a theme turns on or off: the backdrop, the sheen, the rim light and the shadow
    fn dress(&self, s: &Shape, g: &Glass) -> Result<()> {
        crate::perf::count("comp.dress");
        #[cfg(test)]
        self.dressed.set(self.dressed.get() + 1);
        let t = self.parts();
        if !t.off("backdrop") {
            s.backdrop.SetBrush(&self.backdrop(g.frost.1, if t.off("sat") { 1.0 } else { g.sat })?)?;
        }
        s.backdrop.SetOpacity(g.frost.0.clamp(0.0, 1.0))?;
        s.backdrop.SetIsVisible(g.frost.0 > 0.0 && !t.off("backdrop"))?;
        if let Some(x) = &s.sheen {
            x.SetOpacity(g.highlight)?;
            x.SetIsVisible(g.highlight > 0.0)?;
        }
        if let Some((x, _)) = &s.rim {
            x.SetOpacity(g.rim)?;
            x.SetIsVisible(g.rim > 0.0)?;
        }
        if t.off("border") {
            s.outline.SetIsVisible(false)?;
        }
        self.shade(s, g)
    }

    // The theme's shadow: the live layer for every shape, and for a pill its baked image too, each made the first time
    // it's needed; which one shows is Comp::show's
    fn shade(&self, s: &Shape, g: &Glass) -> Result<()> {
        self.check();
        let on = g.shadow > 0.0 && !self.parts().off("shadow");
        let pill = s.kind.get() == Surface::Pill;
        let mut shadow = s.shadow.borrow_mut();
        if on && shadow.is_none() {
            match self.shadow(&s.visual, &s.clip, s.scale) {
                Ok(l) => {
                    s.lean.Children()?.InsertAtBottom(&l.0)?;
                    *shadow = Some(l);
                }
                Err(e) => self.warn("shadow", &e),
            }
        }
        if let Some((l, ..)) = shadow.as_ref() {
            l.SetOpacity(g.shadow)?;
        }
        drop(shadow);
        let mut baked = s.baked.borrow_mut();
        // A pill grown into the bar, or its image lost with its device: gone (made again on its next rest)
        if !pill || s.switch.lost.swap(false, Relaxed) {
            if let Some(b) = baked.take() {
                s.lean.Children()?.Remove(&b.sprite)?;
            }
        }
        if pill && on && baked.is_none() && self.bake.get() {
            match self.baked(s) {
                Ok(b) => {
                    s.lean.Children()?.InsertAtBottom(&b.sprite)?;
                    *baked = Some(b);
                    let mut bakes = self.bakes.lock().unwrap();
                    bakes.retain(|w| w.strong_count() > 0);
                    bakes.push(Arc::downgrade(&s.switch));
                }
                Err(e) => self.unbake(&e),
            }
        }
        if let Some(b) = baked.as_ref() {
            b.sprite.SetOpacity(g.shadow)?;
        }
        drop(baked);
        self.show(s)
    }

    // Shows the shadow pure::shadow_way picks for the shape now, and keeps what the end of a size animation on it puts
    // back. The two differ by at most 3 levels at rest, so they swap without a pop.
    fn show(&self, s: &Shape) -> Result<()> {
        let on = self.theme_of(s).glass(s.kind.get(), s.scale).shadow > 0.0 && !self.parts().off("shadow");
        let (baked, live) = (s.baked.borrow(), s.shadow.borrow());
        let ready = baked.is_some() && !s.switch.lost.load(Relaxed);
        let way = |sizing| shadow_way(s.kind.get() == Surface::Pill, on, s.bent.get(), sizing, ready);
        let now = way(s.switch.running.load(Relaxed));
        if let Some(b) = baked.as_ref() {
            b.sprite.SetIsVisible(now == ShadowWay::Baked)?;
        }
        if let Some((l, ..)) = live.as_ref() {
            l.SetIsVisible(now == ShadowWay::Live)?;
        }
        *s.switch.back.lock().unwrap() = match (way(false), baked.as_ref(), live.as_ref()) {
            (ShadowWay::Baked, Some(b), Some((l, ..))) => Some((b.sprite.clone(), l.clone())),
            _ => None,
        };
        Ok(())
    }

    // A size animation (`go`) on a pill with a baked shadow whose size `moves`: its live shadow, which follows the size
    // exactly, until a scoped batch round the animation completes; then the baked one again, unless a newer animation
    // has started since (or a bend, a theme without a shadow, a lost device has cleared Switch::back)
    fn sized(&self, s: &Shape, moves: bool, go: impl FnOnce() -> Result<()>) -> Result<()> {
        if !moves || s.baked.borrow().is_none() {
            return go();
        }
        let Ok(batch) = self.c.CreateScopedBatch(CompositionBatchTypes::Animation) else { return go() };
        let n = s.switch.newest.fetch_add(1, Relaxed) + 1;
        s.switch.running.store(true, Relaxed);
        let shown = self.show(s);
        let went = go();
        let switch = s.switch.clone();
        let ended = batch.End().and_then(|_| {
            batch.Completed(&TypedEventHandler::new(move |_, _| {
                if switch.newest.load(Relaxed) == n {
                    switch.running.store(false, Relaxed);
                    if let Some((b, l)) = switch.back.lock().unwrap().as_ref() {
                        l.SetIsVisible(false)?;
                        b.SetIsVisible(true)?;
                    }
                }
                Ok(())
            }))
        });
        // No end to wait for (or the live one never showed): as at rest at once
        if shown.is_err() || ended.is_err() {
            s.switch.running.store(false, Relaxed);
            let _ = self.show(s);
        }
        went
    }

    // A pill's baked shadow, sized as Comp::shadow's layer: at rest its image drawn 1:1
    fn baked(&self, s: &Shape) -> Result<Baked> {
        let c = &self.c;
        let image = c.CreateSurfaceBrush()?;
        // Its default (Uniform) keeps the image's aspect, so a nine-grid over it wouldn't stretch the middle
        image.SetStretch(CompositionStretch::Fill)?;
        let grid = c.CreateNineGridBrush()?;
        grid.SetSource(&image)?;
        let sprite = c.CreateSpriteVisual()?;
        sprite.SetBrush(&grid)?;
        let b = Baked { sprite, image, grid, key: Cell::new([0.0; 5]), pad: shadow_pad(s.scale).2 };
        self.roomy(&b.sprite.cast()?, &s.visual, b.pad)?;
        self.swap(s, &b)?;
        Ok(b)
    }

    // A shape's resting size from now on (rect, spring, fall, frames, disc): its baked shadow takes that size's image (or
    // is made again after a lost device). True when the size changes or is already on its way somewhere.
    fn rest(&self, s: &Shape, w: f32, h: f32) -> bool {
        self.check();
        let moves = s.size.replace((w, h)) != (w, h) || s.switch.running.load(Relaxed);
        let swapped = if s.switch.lost.load(Relaxed) { Ok(()) } else { s.baked.borrow().as_ref().map_or(Ok(()), |b| self.swap(s, b)) };
        if let Err(e) = &swapped {
            self.unbake(e);
            s.switch.lost.store(true, Relaxed);
        }
        if s.switch.lost.load(Relaxed) {
            let _ = self.shade(s, &self.theme_of(s).glass(s.kind.get(), s.scale));
        }
        moves
    }

    fn swap(&self, s: &Shape, b: &Baked) -> Result<()> {
        let (sigma, dy, pad) = shadow_pad(s.scale);
        let (w, h) = s.size.get();
        let (w, h) = (w.round().max(1.0), h.round().max(1.0));
        let r = (h / 2.0).min(s.radius.get());
        // Past both ends and their blur the shadow's straight middle is the same in every column, so a wider pill
        // stretches the capped image exactly: one image per height, whatever the widths
        let key = [w.min(2.0 * r + 6.0 * sigma + 2.0), h, r, sigma, dy];
        if b.key.get() == key {
            return Ok(());
        }
        b.image.SetSurface(&self.bake(key)?)?;
        // The corners, the ends and their blur 1:1; at least a pixel of the middle (a circle's centre) left to stretch
        let x = (pad + r + 3.0 * sigma).min(((key[0] + 2.0 * pad - 1.0) / 2.0).floor());
        let y = (pad + r + 3.0 * sigma).min(((h + 2.0 * pad - 1.0) / 2.0).floor());
        b.grid.SetInsetsWithValues(x, y, x, y)?;
        b.key.set(key);
        Ok(())
    }

    // A bake failed: on a lost device, Comp::check's way (made again later); else rondell.log says why once, and every
    // shadow is live from now on
    fn unbake(&self, e: &windows::core::Error) {
        if [DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET].contains(&e.code()) {
            self.device.store(0, Relaxed);
            return self.check();
        }
        self.warn("baked shadow", e);
        self.bake.set(false);
    }

    // A lost device (a driver reset, a display change) takes the baked images with it: every pill shows its live
    // shadow (Watch does that as it happens; this catches it before a bake otherwise), and the next bake makes a new
    // device and the images again
    fn check(&self) {
        #[cfg(test)]
        let lost = self.lose.take();
        #[cfg(not(test))]
        let lost = false;
        let lost = lost
            || self
                .baker
                .borrow()
                .as_ref()
                .is_some_and(|(d3d, ..)| self.device.load(Relaxed) != self.made.get() || unsafe { d3d.GetDeviceRemovedReason() }.is_err());
        if !lost {
            return;
        }
        crate::log("glass: the baked shadows' device was lost; live shadows until they're made again");
        *self.baker.borrow_mut() = None;
        self.baked.borrow_mut().clear();
        lose(&self.bakes);
    }

    // The shadow Comp::shadow casts from a w × h rounded rect (`key`, device px), drawn once with the same Direct2D
    // effects on a device of our own, so it costs the compositor no blur
    fn bake(&self, key: [f32; 5]) -> Result<CompositionDrawingSurface> {
        if let Some((_, d)) = self.baked.borrow().iter().find(|(k, _)| *k == key) {
            return Ok(d.clone());
        }
        let [w, h, r, sigma, dy] = key;
        let pad = (3.0 * sigma + dy).ceil();
        let mut baker = self.baker.borrow_mut();
        if baker.is_none() {
            let _p = crate::perf::span("comp.baker");
            *baker = Some(self.baker()?);
        }
        let _p = crate::perf::span("comp.bake");
        let Some((_, device, rec, _)) = baker.as_ref() else { unreachable!() };
        let (iw, ih) = (w + 2.0 * pad, h + 2.0 * pad);
        let d = device.CreateDrawingSurface(Size { Width: iw, Height: ih }, DirectXPixelFormat::B8G8R8A8UIntNormalized, DirectXAlphaMode::Premultiplied)?;
        unsafe {
            // The caster, black, where the layer's fill is
            let caster = rec.CreateCommandList()?;
            rec.SetTarget(&caster);
            rec.BeginDraw();
            let black = rec.CreateSolidColorBrush(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }, None)?;
            let rect = D2D_RECT_F { left: pad, top: pad, right: pad + w, bottom: pad + h };
            rec.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect, radiusX: r, radiusY: r }, &black);
            rec.EndDraw(None, None)?;
            caster.Close()?;
            let draw = d.cast::<ICompositionDrawingSurfaceInterop>()?;
            let mut at = POINT::default();
            let dc: ID2D1DeviceContext = draw.BeginDraw(None, &mut at)?;
            let drawn = (|| -> Result<()> {
                let fx = |id: &GUID, props: &[(D2D1_PROPERTY_TYPE, &[u8])], inputs: &[ID2D1Image]| -> Result<ID2D1Effect> {
                    let e = dc.CreateEffect(id)?;
                    for (i, (t, v)) in props.iter().enumerate() {
                        e.SetValue(i as u32, *t, v)?;
                    }
                    for (i, x) in inputs.iter().enumerate() {
                        e.SetInput(i as u32, x, false);
                    }
                    Ok(e)
                };
                let enumv = |v: u32| v.to_ne_bytes();
                // As Fx::blur (balanced, soft) and the cut. Not the move down: the compositor draws the live one without
                // it (shadow_shots measures), and this is to look the same.
                let caster: ID2D1Image = caster.cast()?;
                let blurred = fx(
                    &CLSID_D2D1_GAUSSIAN_BLUR,
                    &[(D2D1_PROPERTY_TYPE_FLOAT, &sigma.to_ne_bytes()), (D2D1_PROPERTY_TYPE_ENUM, &enumv(1)), (D2D1_PROPERTY_TYPE_ENUM, &enumv(0))],
                    std::slice::from_ref(&caster),
                )?;
                let cut = fx(&CLSID_D2D1_COMPOSITE, &[(D2D1_PROPERTY_TYPE_ENUM, &enumv(5))], &[blurred.GetOutput()?, caster])?;
                let (x, y) = (at.x as f32, at.y as f32);
                dc.PushAxisAlignedClip(&D2D_RECT_F { left: x, top: y, right: x + iw, bottom: y + ih }, D2D1_ANTIALIAS_MODE_ALIASED);
                dc.Clear(Some(&D2D1_COLOR_F::default()));
                dc.DrawImage(&cut.GetOutput()?, Some(&Vector2 { X: x, Y: y }), None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
                dc.PopAxisAlignedClip();
                Ok(())
            })();
            draw.EndDraw()?;
            drawn?;
        }
        self.baked.borrow_mut().push((key, d.clone()));
        Ok(d)
    }

    // Once after startup (App::warm_glass): the shadow's devices are made before the first ring, whose first frame
    // otherwise waits for them (`comp.baker`: tens of ms, more on a slow PC with its driver cold). Only when ring pills
    // wear a shadow; they live as long as they would after that ring.
    pub fn warm_baker(&self) {
        let worn = self.worn_as(self.theme.get()).glass(Surface::Pill, 1.0);
        if !self.bake.get() || worn.shadow <= 0.0 || self.parts().off("shadow") || self.baker.borrow().is_some() {
            return;
        }
        let _p = crate::perf::span("comp.baker");
        match self.baker() {
            Ok(b) => *self.baker.borrow_mut() = Some(b),
            Err(e) => self.unbake(&e),
        }
    }

    // A Direct2D device on Direct3D (hardware, else WARP) the compositor's drawing surfaces take, and a context of it
    // that records the shadows' casters (the Direct3D device kept for Comp::check), and its Watch
    fn baker(&self) -> Result<(ID3D11Device, CompositionGraphicsDevice, ID2D1DeviceContext, Option<Watch>)> {
        unsafe {
            let mut d3d = None;
            let mut make = |kind: D3D_DRIVER_TYPE| {
                D3D11CreateDevice(None, kind, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut d3d), None, None)
            };
            make(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| make(D3D_DRIVER_TYPE_WARP))?;
            let Some(d3d) = d3d else { unreachable!() };
            let props = D2D1_CREATION_PROPERTIES { threadingMode: D2D1_THREADING_MODE_MULTI_THREADED, ..Default::default() };
            let d2d = D2D1CreateDevice(&d3d.cast::<IDXGIDevice>()?, Some(&props))?;
            let rec = d2d.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let device = self.c.cast::<ICompositorInterop>()?.CreateGraphicsDevice(&d2d)?;
            let tag = self.made.get() + 1;
            let to = Lost { queue: self.queue.DispatcherQueue()?, bakes: self.bakes.clone(), device: self.device.clone(), tag };
            let watch = Watch::new(&d3d, to).map_err(|e| self.warn("device watch", &e)).ok();
            self.made.set(tag);
            self.device.store(tag, Relaxed);
            Ok((d3d, device, rec, watch))
        }
    }

    // Liquid glass's sheen, as CSS draws linear-gradient(170deg, …) across the shape's size as it changes: white at the
    // top, clear from 30 % to 80 %, 40 % of it at the bottom; its opacity is the theme's highlight
    fn sheen(&self, v: &ContainerVisual) -> Result<SpriteVisual> {
        let c = &self.c;
        let brush = c.CreateLinearGradientBrush()?;
        brush.SetMappingMode(CompositionMappingMode::Absolute)?;
        for (at, a) in [(0.0, 255), (0.3, 0), (0.8, 0), (1.0, 102)] {
            brush.ColorStops()?.Append(&c.CreateColorGradientStopWithOffsetAndColor(at, Color { A: a, R: 255, G: 255, B: 255 })?)?;
        }
        // The gradient line runs through the centre at 170° (sin, -cos = 0.1736, 0.9848), as long as the shape is along it
        const LEN: &str = "(0.1736 * v.Size.X + 0.9848 * v.Size.Y)";
        brush.StartAnimation(h!("StartPoint"), &self.expr(&format!("Vector2(v.Size.X / 2 - 0.0868 * {LEN}, v.Size.Y / 2 - 0.4924 * {LEN})"), v, 0.0)?)?;
        brush.StartAnimation(h!("EndPoint"), &self.expr(&format!("Vector2(v.Size.X / 2 + 0.0868 * {LEN}, v.Size.Y / 2 + 0.4924 * {LEN})"), v, 0.0)?)?;
        let sheen = c.CreateSpriteVisual()?;
        sheen.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        sheen.SetBrush(&brush)?;
        Ok(sheen)
    }

    // Liquid glass's rim light: a 1 px line on the border's, white at the top left fading to a third of that at the
    // bottom right; its opacity is the theme's rim
    fn rim(&self, edge: &CompositionRoundedRectangleGeometry, v: &ContainerVisual, room: f32) -> Result<(ShapeVisual, CompositionSpriteShape)> {
        let c = &self.c;
        let brush = c.CreateLinearGradientBrush()?;
        brush.SetStartPoint(Vector2 { X: 0.0, Y: 0.0 })?;
        brush.SetEndPoint(Vector2 { X: 1.0, Y: 1.0 })?;
        for (at, a) in [(0.0, 255), (0.35, 255), (0.65, 85), (1.0, 85)] {
            brush.ColorStops()?.Append(&c.CreateColorGradientStopWithOffsetAndColor(at, Color { A: a, R: 255, G: 255, B: 255 })?)?;
        }
        let line = c.CreateSpriteShapeWithGeometry(edge)?;
        line.SetStrokeBrush(&brush)?;
        line.SetStrokeThickness(1.0)?;
        line.SetOffset(Vector2 { X: room, Y: room })?;
        let rim = c.CreateShapeVisual()?;
        self.roomy(&rim.cast()?, v, room)?;
        rim.Shapes()?.Append(&line)?;
        Ok((rim, line))
    }

    // A part of the glass that reaches `room` past the shape on every side
    fn roomy(&self, x: &Visual, v: &ContainerVisual, room: f32) -> Result<()> {
        x.SetOffset(Vector3 { X: -room, Y: -room, Z: 0.0 })?;
        x.StartAnimation(h!("Size"), &self.expr("v.Size + Vector2(r * 2, r * 2)", v, room)?)
    }

    // The theme's drop shadow: the shape's fill blurred and moved down, with the shape itself cut out of it so it never
    // darkens the glass above it (CSS's outer box-shadow). A layer under the clipped glass, padded to hold the blur.
    fn shadow(
        &self,
        v: &ContainerVisual,
        clip: &CompositionRoundedRectangleGeometry,
        scale: f32,
    ) -> Result<(LayerVisual, CompositionSpriteShape, CompositionRoundedRectangleGeometry)> {
        let c = &self.c;
        let (sigma, dy, pad) = shadow_pad(scale);
        let factory = {
            let mut fx = self.shadow_fx.borrow_mut();
            match fx.as_ref().filter(|(k, _)| *k == (sigma, dy)) {
                Some((_, f)) => f.clone(),
                None => {
                    let content = || -> Result<IGraphicsEffectSource> { CompositionEffectSourceParameter::Create(h!("layer"))?.cast() };
                    let blurred = Fx::blur(sigma, false, content()?)?;
                    // D2D1_2DAFFINETRANSFORM_PROP_INTERPOLATION_MODE (linear), _BORDER_MODE (soft), _TRANSFORM_MATRIX, _SHARPNESS
                    let down: IPropertyValue = PropertyValue::CreateSingleArray(&[1.0, 0.0, 0.0, 1.0, 0.0, dy])?.cast()?;
                    let moved: IGraphicsEffectSource =
                        Fx { id: CLSID_D2D1_2D_AFFINE_TRANSFORM, props: vec![uint(1)?, uint(0)?, down, single(0.0)?], sources: vec![blurred] }.into();
                    // D2D1_COMPOSITE_PROP_MODE: DESTINATION_OUT, the shadow where the shape isn't
                    let cut: IGraphicsEffect = Fx { id: CLSID_D2D1_COMPOSITE, props: vec![uint(5)?], sources: vec![moved, content()?] }.into();
                    let f = c.CreateEffectFactory(&cut)?;
                    *fx = Some(((sigma, dy), f.clone()));
                    f
                }
            }
        };
        let fill = c.CreateRoundedRectangleGeometry()?;
        fill.StartAnimation(h!("Size"), &self.expr("v.Size", clip, 0.0)?)?;
        fill.StartAnimation(h!("CornerRadius"), &self.expr("v.CornerRadius", clip, 0.0)?)?;
        let shape = c.CreateSpriteShapeWithGeometry(&fill)?;
        shape.SetFillBrush(&c.CreateColorBrushWithColor(Color { A: 255, R: 0, G: 0, B: 0 })?)?;
        shape.SetOffset(Vector2 { X: pad, Y: pad })?;
        // As big as the layer, so a stretched outline (Comp::outline) still casts all of its shadow
        let caster = c.CreateShapeVisual()?;
        caster.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        caster.Shapes()?.Append(&shape)?;
        let layer = c.CreateLayerVisual()?;
        layer.SetOffset(Vector3 { X: -pad, Y: -pad, Z: 0.0 })?;
        layer.StartAnimation(h!("Size"), &self.expr("v.Size + Vector2(r * 2, r * 2)", v, pad)?)?;
        layer.Children()?.InsertAtTop(&caster)?;
        layer.SetEffect(&factory.CreateBrush()?)?;
        Ok((layer, shape, fill))
    }

    // Once per part that can't be made: why, in rondell.log
    fn warn(&self, what: &'static str, e: &windows::core::Error) {
        let mut warned = self.warned.borrow_mut();
        if !warned.contains(&what) {
            warned.push(what);
            crate::log(&format!("glass: no {what}: {e}"));
        }
    }

    // Corner radius = half the height (a pill), but at most `r`
    pub fn max_radius(&self, s: &Shape, r: f32) -> Result<()> {
        s.radius.set(r);
        s.clip.StartAnimation(h!("CornerRadius"), &self.expr("Vector2(Min(v.Size.Y / 2, r), Min(v.Size.Y / 2, r))", &s.visual, r)?)?;
        s.edge.StartAnimation(h!("CornerRadius"), &self.expr("Vector2(Min(v.Size.Y / 2, r) - 0.5, Min(v.Size.Y / 2, r) - 0.5)", &s.visual, r)?)
    }

    pub fn remove(&self, s: &Shape) {
        if let Ok(children) = s.visual.Parent().and_then(|p| p.Children()) {
            let _ = children.Remove(&s.visual);
        }
    }

    // Moves / resizes a shape over `dur` ms (0 = at once), snappy: most of the motion happens early
    pub fn rect(&self, s: &Shape, r: R, dur: u32) -> Result<()> {
        self.rect_eased(s, r, dur, &self.ease)
    }

    // Opening the answer panel: starts at once, then glides to a soft stop
    pub fn grow(&self, s: &Shape, r: R, dur: u32) -> Result<()> {
        self.rect_eased(s, r, dur, &self.grow)
    }

    fn rect_eased(&self, s: &Shape, r: R, dur: u32, ease: &CompositionEasingFunction) -> Result<()> {
        let moves = self.rest(s, r.w, r.h) && dur > 0;
        self.sized(s, moves, || self.play_rect(s, r, dur, ease))
    }

    fn play_rect(&self, s: &Shape, r: R, dur: u32, ease: &CompositionEasingFunction) -> Result<()> {
        let v = &s.visual;
        if dur == 0 {
            v.StopAnimation(h!("Offset"))?;
            v.StopAnimation(h!("Size"))?;
            v.SetOffset(Vector3 { X: r.x, Y: r.y, Z: 0.0 })?;
            return v.SetSize(Vector2 { X: r.w, Y: r.h });
        }
        let a = self.c.CreateVector3KeyFrameAnimation()?;
        a.InsertKeyFrameWithEasingFunction(1.0, Vector3 { X: r.x, Y: r.y, Z: 0.0 }, ease)?;
        a.SetDuration(ms(dur))?;
        v.StartAnimation(h!("Offset"), &a)?;
        let b = self.c.CreateVector2KeyFrameAnimation()?;
        b.InsertKeyFrameWithEasingFunction(1.0, Vector2 { X: r.w, Y: r.h }, ease)?;
        b.SetDuration(ms(dur))?;
        v.StartAnimation(h!("Size"), &b)
    }

    pub fn opacity(&self, s: &Shape, to: f32, dur: u32, delay: u32) -> Result<()> {
        let a = self.c.CreateScalarKeyFrameAnimation()?;
        a.InsertKeyFrameWithEasingFunction(1.0, to, &self.ease)?;
        a.SetDuration(ms(dur.max(1)))?;
        a.SetDelayTime(ms(delay))?;
        s.visual.StartAnimation(h!("Opacity"), &a)
    }

    // Puts a shape at once as a disc `d` px across centred at (cx, cy), laid on a ball by the 2D affine `m` about its
    // centre (pure::DiscPose: its x goes to (m[0], m[1]), its y to (m[2], m[3])), with `opacity`: a sphere ring's disc,
    // every tick it moves (app.rs sphere_tick; nothing animates those while it is open, so there is nothing to stop). The
    // matrix is on the glass inside the visual, so the rounded-rect clip, the backdrop's blur and the border all follow
    // it (a disc toward the rim is an ellipse), and the visual's own offset, scale and opacity still animate the close
    // (Comp::draw_disc).
    pub fn disc(&self, s: &Shape, (cx, cy): (f32, f32), d: f32, m: [f32; 4], opacity: f32) -> Result<()> {
        self.rest(s, d, d);
        let v = &s.visual;
        v.SetOffset(Vector3 { X: cx - d / 2.0, Y: cy - d / 2.0, Z: 0.0 })?;
        v.SetSize(Vector2 { X: d, Y: d })?;
        v.SetOpacity(opacity)?;
        let c = d / 2.0;
        s.lean.SetTransformMatrix(Matrix4x4 {
            M11: m[0],
            M12: m[1],
            M21: m[2],
            M22: m[3],
            M33: 1.0,
            M41: c - c * (m[0] + m[2]),
            M42: c - c * (m[1] + m[3]),
            M44: 1.0,
            ..Default::default()
        })
    }

    // The disc lies flat again (the chosen one, as it becomes the bar)
    pub fn unskew(&self, s: &Shape) -> Result<()> {
        s.lean.SetTransformMatrix(Matrix4x4 { M11: 1.0, M22: 1.0, M33: 1.0, M44: 1.0, ..Default::default() })
    }

    // A sphere ring's ghost slots (app.rs sphere_tick): `n` faint dashed discs with no glass, one sprite shape each in a
    // visual under every shape, unseen until placed (Comp::ghost); made once and kept
    pub fn ghosts(&self, n: usize) -> Result<Ghosts> {
        let c = &self.c;
        let visual = c.CreateShapeVisual()?;
        visual.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        let mut discs = Vec::with_capacity(n);
        for _ in 0..n {
            let circle = c.CreateEllipseGeometry()?;
            let fill = c.CreateColorBrushWithColor(GHOST_CLEAR)?;
            let line = c.CreateColorBrushWithColor(GHOST_CLEAR)?;
            let shape = c.CreateSpriteShapeWithGeometry(&circle)?;
            shape.SetFillBrush(&fill)?;
            shape.SetStrokeBrush(&line)?;
            // The hairline and its dashes stay as thin on a squashed ghost as on a round one
            shape.SetIsStrokeNonScaling(true)?;
            visual.Shapes()?.Append(&shape)?;
            discs.push(Ghost { shape, circle, fill, line });
        }
        self.root.Children()?.InsertAtBottom(&visual)?;
        Ok(Ghosts { visual, discs })
    }

    // The ghosts of a ball whose discs are `d` px across at the front (`scale`: device px per logical px), shown at once
    // and every one unseen until placed
    pub fn ghosts_open(&self, g: &Ghosts, d: f32, scale: f32) -> Result<()> {
        g.visual.StopAnimation(h!("Opacity"))?;
        g.visual.SetOpacity(1.0)?;
        for x in &g.discs {
            x.circle.SetRadius(Vector2 { X: d / 2.0, Y: d / 2.0 })?;
            x.shape.SetStrokeThickness(scale)?;
            // 4 px on, 4 px off (in units of the stroke's thickness)
            let dash = x.shape.StrokeDashArray()?;
            dash.Clear()?;
            dash.Append(4.0)?;
            dash.Append(4.0)?;
            x.fill.SetColor(GHOST_CLEAR)?;
            x.line.SetColor(GHOST_CLEAR)?;
        }
        Ok(())
    }

    // Ghost i centred at (cx, cy), laid on the ball by the affine `m` about its centre (as Comp::disc), at `opacity`
    pub fn ghost(&self, g: &Ghosts, i: usize, (cx, cy): (f32, f32), m: [f32; 4], opacity: f32) -> Result<()> {
        let Some(x) = g.discs.get(i) else { return Ok(()) };
        x.shape.SetTransformMatrix(Matrix3x2 { M11: m[0], M12: m[1], M21: m[2], M22: m[3], M31: cx, M32: cy })?;
        let white = |a: f32| Color { A: (a * opacity.clamp(0.0, 1.0) * 255.0).round() as u8, R: 255, G: 255, B: 255 };
        x.fill.SetColor(white(GHOST_FILL))?;
        x.line.SetColor(white(GHOST_LINE))
    }

    // The ghosts fade out over `dur` ms (0: at once)
    pub fn ghosts_hide(&self, g: &Ghosts, dur: u32) -> Result<()> {
        if dur == 0 {
            g.visual.StopAnimation(h!("Opacity"))?;
            return g.visual.SetOpacity(0.0);
        }
        let a = self.c.CreateScalarKeyFrameAnimation()?;
        a.InsertKeyFrameWithEasingFunction(1.0, 0.0, &self.ease)?;
        a.SetDuration(ms(dur))?;
        g.visual.StartAnimation(h!("Opacity"), &a)
    }

    // Puts a shape in front of the others (a sphere ring's discs, stacked back to front by depth)
    pub fn raise(&self, s: &Shape) -> Result<()> {
        let kids = s.visual.Parent()?.Children()?;
        kids.Remove(&s.visual)?;
        kids.InsertAtTop(&s.visual)
    }

    // Render element's frame (mark.rs) on its own layer, in place of the last one: a rounded-rect stroke whose centre
    // line is `line` (the layer's px) with `radius` corners. Draw: the stroke traces its outline from the start of the path all
    // the way round (TrimEnd 0 → 1, an SVG path's draw-in) on the compositor; Fade: fades in; None: there at once.
    pub fn frame(&self, layer: &Layer, line: R, radius: f32, thickness: f32, color: Color, anim: BoxAnim) -> Result<()> {
        let c = &self.c;
        let path = c.CreateRoundedRectangleGeometry()?;
        path.SetOffset(Vector2 { X: line.x, Y: line.y })?;
        path.SetSize(Vector2 { X: line.w, Y: line.h })?;
        path.SetCornerRadius(Vector2 { X: radius, Y: radius })?;
        let stroke = c.CreateSpriteShapeWithGeometry(&path)?;
        stroke.SetStrokeBrush(&c.CreateColorBrushWithColor(color)?)?;
        stroke.SetStrokeThickness(thickness)?;
        stroke.SetStrokeLineJoin(CompositionStrokeLineJoin::Round)?;
        stroke.SetStrokeStartCap(CompositionStrokeCap::Round)?;
        stroke.SetStrokeEndCap(CompositionStrokeCap::Round)?;
        let v = c.CreateShapeVisual()?;
        v.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        v.Shapes()?.Append(&stroke)?;
        let kids = layer.root.Children()?;
        kids.RemoveAll()?;
        kids.InsertAtTop(&v)?;
        match anim {
            BoxAnim::Draw => {
                let [x1, y1, x2, y2] = BOX_DRAW_EASE;
                let ease = c.CreateCubicBezierEasingFunction(Vector2 { X: x1, Y: y1 }, Vector2 { X: x2, Y: y2 })?;
                path.SetTrimEnd(0.0)?;
                let a = c.CreateScalarKeyFrameAnimation()?;
                a.InsertKeyFrameWithEasingFunction(1.0, 1.0, &ease)?;
                a.SetDuration(ms(BOX_DRAW_MS))?;
                path.StartAnimation(h!("TrimEnd"), &a)
            }
            BoxAnim::Fade => {
                v.SetOpacity(0.0)?;
                let a = c.CreateScalarKeyFrameAnimation()?;
                a.InsertKeyFrameWithEasingFunction(1.0, 1.0, &self.ease)?;
                a.SetDuration(ms(BOX_FADE_MS))?;
                v.StartAnimation(h!("Opacity"), &a)
            }
            BoxAnim::None => Ok(()),
        }
    }

    pub fn scale(&self, s: &Shape, from: Option<f32>, to: f32, dur: u32, delay: u32) -> Result<()> {
        if let Some(f) = from {
            s.visual.SetScale(Vector3 { X: f, Y: f, Z: 1.0 })?;
        }
        let a = self.c.CreateVector3KeyFrameAnimation()?;
        a.InsertKeyFrameWithEasingFunction(1.0, Vector3 { X: to, Y: to, Z: 1.0 }, &self.ease)?;
        a.SetDuration(ms(dur.max(1)))?;
        a.SetDelayTime(ms(delay))?;
        s.visual.StartAnimation(h!("Scale"), &a)
    }

    pub fn tint(&self, s: &Shape, color: Color, dur: u32) -> Result<()> {
        let a = self.c.CreateColorKeyFrameAnimation()?;
        a.InsertKeyFrameWithEasingFunction(1.0, color, &self.ease)?;
        a.SetDuration(ms(dur.max(1)))?;
        s.tint.cast::<CompositionObject>()?.StartAnimation(h!("Color"), &a)
    }

    // Moves / resizes a shape on a spring: `response` ms, damping ratio `z`, after `delay` ms,
    // from wherever it is; with `from`, it also scales from that to 1 on the same spring. Key frames off the spring
    // (pure::spring_keys), so it overshoots and settles.
    pub fn spring(&self, s: &Shape, r: R, from: Option<f32>, response: f32, z: f32, delay: u32) -> Result<()> {
        let moves = self.rest(s, r.w, r.h);
        self.sized(s, moves, || self.play_spring(s, r, from, response, z, delay))
    }

    fn play_spring(&self, s: &Shape, r: R, from: Option<f32>, response: f32, z: f32, delay: u32) -> Result<()> {
        let v = &s.visual;
        let (len, keys) = spring_keys(response, z);
        let offset = self.c.CreateVector3KeyFrameAnimation()?;
        offset.SetVector3Parameter(h!("to"), Vector3 { X: r.x, Y: r.y, Z: 0.0 })?;
        let size = self.c.CreateVector2KeyFrameAnimation()?;
        size.SetVector2Parameter(h!("to"), Vector2 { X: r.w, Y: r.h })?;
        let scale = self.c.CreateVector3KeyFrameAnimation()?;
        for &(at, k) in &keys {
            let e = HSTRING::from(format!("this.StartingValue + (to - this.StartingValue) * {k}"));
            offset.InsertExpressionKeyFrameWithEasingFunction(at, &e, &self.linear)?;
            size.InsertExpressionKeyFrameWithEasingFunction(at, &e, &self.linear)?;
            let f = from.unwrap_or(1.0);
            let k = f + (1.0 - f) * k;
            scale.InsertKeyFrameWithEasingFunction(at, Vector3 { X: k, Y: k, Z: 1.0 }, &self.linear)?;
        }
        for a in [&offset, &scale] {
            a.SetDuration(ms(len))?;
            a.SetDelayTime(ms(delay))?;
        }
        size.SetDuration(ms(len))?;
        size.SetDelayTime(ms(delay))?;
        v.StartAnimation(h!("Offset"), &offset)?;
        v.StartAnimation(h!("Size"), &size)?;
        if let Some(f) = from {
            v.SetScale(Vector3 { X: f, Y: f, Z: 1.0 })?;
            v.StartAnimation(h!("Scale"), &scale)?;
        }
        Ok(())
    }

    // Draws a shape into `r` over `dur` ms after `delay`, slow then fast, shrinking it to `scale` (a ring pill going back
    // into the cursor, the prompt bar into a circle)
    pub fn fall(&self, s: &Shape, r: R, scale: Option<f32>, dur: u32, delay: u32) -> Result<()> {
        let moves = self.rest(s, r.w, r.h);
        self.sized(s, moves, || self.play_fall(s, r, scale, dur, delay))
    }

    fn play_fall(&self, s: &Shape, r: R, scale: Option<f32>, dur: u32, delay: u32) -> Result<()> {
        let v = &s.visual;
        let offset = self.c.CreateVector3KeyFrameAnimation()?;
        offset.InsertKeyFrameWithEasingFunction(1.0, Vector3 { X: r.x, Y: r.y, Z: 0.0 }, &self.fall)?;
        offset.SetDuration(ms(dur.max(1)))?;
        offset.SetDelayTime(ms(delay))?;
        let size = self.c.CreateVector2KeyFrameAnimation()?;
        size.InsertKeyFrameWithEasingFunction(1.0, Vector2 { X: r.w, Y: r.h }, &self.fall)?;
        size.SetDuration(ms(dur.max(1)))?;
        size.SetDelayTime(ms(delay))?;
        v.StartAnimation(h!("Offset"), &offset)?;
        v.StartAnimation(h!("Size"), &size)?;
        if let Some(k) = scale {
            let to = self.c.CreateVector3KeyFrameAnimation()?;
            to.InsertKeyFrameWithEasingFunction(1.0, Vector3 { X: k, Y: k, Z: 1.0 }, &self.fall)?;
            to.SetDuration(ms(dur.max(1)))?;
            to.SetDelayTime(ms(delay))?;
            v.StartAnimation(h!("Scale"), &to)?;
        }
        Ok(())
    }

    // A sphere ring's disc drawn into the cursor (app.rs sphere_draw_in): after `delay` ms, to `r` over `dur` ms, evenly
    // in and out so the way in reads (fall's slow start left it fading where it was), shrinking to `k` about its centre
    // (it keeps its size, so the tilt it lies at lands on the cursor with it), as clear as it was until half way, then
    // fading out. With `swell` it grows to that over the delay first (the selected disc, which leaves last). One
    // animation per property, so the swell isn't cut off by a delayed one.
    pub fn draw_disc(&self, s: &Shape, r: R, k: f32, swell: Option<f32>, dur: u32, delay: u32) -> Result<()> {
        let v = &s.visual;
        let len = (delay + dur).max(1);
        let go = delay as f32 / len as f32;
        let hold = h!("this.StartingValue");
        let offset = self.c.CreateVector3KeyFrameAnimation()?;
        let scale = self.c.CreateVector3KeyFrameAnimation()?;
        let opacity = self.c.CreateScalarKeyFrameAnimation()?;
        if go > 0.0 {
            offset.InsertExpressionKeyFrameWithEasingFunction(go, hold, &self.linear)?;
            match swell {
                Some(w) => scale.InsertKeyFrameWithEasingFunction(go, Vector3 { X: w, Y: w, Z: 1.0 }, &self.ease)?,
                None => scale.InsertExpressionKeyFrameWithEasingFunction(go, hold, &self.linear)?,
            }
        }
        offset.InsertKeyFrameWithEasingFunction(1.0, Vector3 { X: r.x, Y: r.y, Z: 0.0 }, &self.smooth)?;
        scale.InsertKeyFrameWithEasingFunction(1.0, Vector3 { X: k, Y: k, Z: 1.0 }, &self.smooth)?;
        opacity.InsertExpressionKeyFrameWithEasingFunction(go + (1.0 - go) / 2.0, hold, &self.linear)?;
        opacity.InsertKeyFrameWithEasingFunction(1.0, 0.0, &self.linear)?;
        for a in [&offset, &scale] {
            a.SetDuration(ms(len))?;
        }
        opacity.SetDuration(ms(len))?;
        v.StartAnimation(h!("Offset"), &offset)?;
        v.StartAnimation(h!("Scale"), &scale)?;
        v.StartAnimation(h!("Opacity"), &opacity)
    }

    // Plays key frames (progress, rect, scale, opacity) over `len` ms after `delay`, straight from one to the next: a ring
    // pill's open or close as pure.rs works it out (ring_open_keys, orbit_close). A key at 0 is where it starts, set at
    // once; without one it starts from wherever it is.
    pub fn frames(&self, s: &Shape, keys: &[(f32, R, f32, f32)], len: u32, delay: u32) -> Result<()> {
        let Some(&(_, last, ..)) = keys.last() else { return Ok(()) };
        let moves = self.rest(s, last.w, last.h) || keys.iter().any(|k| (k.1.w, k.1.h) != (last.w, last.h));
        self.sized(s, moves && keys.iter().any(|k| k.0 > 0.0), || self.play_frames(s, keys, len, delay))
    }

    fn play_frames(&self, s: &Shape, keys: &[(f32, R, f32, f32)], len: u32, delay: u32) -> Result<()> {
        let v = &s.visual;
        let keys = match keys.split_first() {
            Some((&(at, r, k, o), rest)) if at <= 0.0 => {
                v.SetOffset(Vector3 { X: r.x, Y: r.y, Z: 0.0 })?;
                v.SetSize(Vector2 { X: r.w, Y: r.h })?;
                v.SetScale(Vector3 { X: k, Y: k, Z: 1.0 })?;
                v.SetOpacity(o)?;
                rest
            }
            _ => keys,
        };
        if keys.is_empty() {
            return Ok(());
        }
        let offset = self.c.CreateVector3KeyFrameAnimation()?;
        let size = self.c.CreateVector2KeyFrameAnimation()?;
        let scale = self.c.CreateVector3KeyFrameAnimation()?;
        let opacity = self.c.CreateScalarKeyFrameAnimation()?;
        for &(at, r, k, o) in keys {
            offset.InsertKeyFrameWithEasingFunction(at, Vector3 { X: r.x, Y: r.y, Z: 0.0 }, &self.linear)?;
            size.InsertKeyFrameWithEasingFunction(at, Vector2 { X: r.w, Y: r.h }, &self.linear)?;
            scale.InsertKeyFrameWithEasingFunction(at, Vector3 { X: k, Y: k, Z: 1.0 }, &self.linear)?;
            opacity.InsertKeyFrameWithEasingFunction(at, o, &self.linear)?;
        }
        for a in [&offset, &scale] {
            a.SetDuration(ms(len.max(1)))?;
            a.SetDelayTime(ms(delay))?;
        }
        size.SetDuration(ms(len.max(1)))?;
        size.SetDelayTime(ms(delay))?;
        opacity.SetDuration(ms(len.max(1)))?;
        opacity.SetDelayTime(ms(delay))?;
        v.StartAnimation(h!("Offset"), &offset)?;
        v.StartAnimation(h!("Size"), &size)?;
        v.StartAnimation(h!("Scale"), &scale)?;
        v.StartAnimation(h!("Opacity"), &opacity)
    }

    // Moves a shape's glass by (dx, dy) device px from where its visual is, whatever animates that (the hovered ring
    // pill's lean)
    pub fn lean(&self, s: &Shape, dx: f32, dy: f32) -> Result<()> {
        s.lean.StopAnimation(h!("Offset"))?;
        s.lean.SetOffset(Vector3 { X: dx, Y: dy, Z: 0.0 })
    }

    // The lean glides away in `dur` ms (a chosen pill as it becomes the bar, a pill drawn back in)
    pub fn unlean(&self, s: &Shape, dur: u32) -> Result<()> {
        let a = self.c.CreateVector3KeyFrameAnimation()?;
        a.InsertKeyFrameWithEasingFunction(1.0, Vector3 { X: 0.0, Y: 0.0, Z: 0.0 }, &self.ease)?;
        a.SetDuration(ms(dur.max(1)))?;
        s.lean.StartAnimation(h!("Offset"), &a)
    }

    // The whole glass (backdrop, tint, sheen, border, rim light, shadow) fades out (`bare`) or back in over `dur` ms, the
    // shape kept: an icon-only ring pill without its background (look.iconBg off) shows only its icon until hovered
    pub fn bare(&self, s: &Shape, bare: bool, dur: u32) -> Result<()> {
        self.dim(s, if bare { 0.0 } else { 1.0 }, dur)
    }

    // The whole glass fades to `to` (1: as it is) over `dur` ms, bare's way, so an animation on the shape itself (frames,
    // opacity) doesn't fight it: a ring a sub ring opened beside (app.rs stash)
    pub fn dim(&self, s: &Shape, to: f32, dur: u32) -> Result<()> {
        if dur == 0 {
            s.lean.StopAnimation(h!("Opacity"))?;
            return s.lean.SetOpacity(to);
        }
        let a = self.c.CreateScalarKeyFrameAnimation()?;
        a.InsertKeyFrameWithEasingFunction(1.0, to, &self.ease)?;
        a.SetDuration(ms(dur))?;
        s.lean.StartAnimation(h!("Opacity"), &a)
    }

    // The 1 px border glides to `to` (a hovered pill's own colour), or back to the theme's (None)
    pub fn edge(&self, s: &Shape, to: Option<Color>, dur: u32) -> Result<()> {
        let to = to.unwrap_or_else(|| color(self.theme_of(s).glass(s.kind.get(), s.scale).border));
        let a = self.c.CreateColorKeyFrameAnimation()?;
        a.InsertKeyFrameWithEasingFunction(1.0, to, &self.ease)?;
        a.SetDuration(ms(dur.max(1)))?;
        s.border.cast::<CompositionObject>()?.StartAnimation(h!("Color"), &a)
    }

    // The border shows `w` device px wide (1: the hairline) after `dur` ms: a hovered ring pill's look.hoverEdge. Its line
    // stays 0.5 px inside the edge, rounded rect or outline, and grows to 2w - 1 there, so the clip cuts what's outside
    // and the rest pills' 1 px border is untouched; set at once if the compositor won't animate it
    pub fn edge_width(&self, s: &Shape, w: f32, dur: u32) -> Result<()> {
        let t = 2.0 * w - 1.0;
        let stroke = s.stroke.cast::<CompositionObject>()?;
        if dur > 0 {
            let a = self.c.CreateScalarKeyFrameAnimation()?;
            a.InsertKeyFrameWithEasingFunction(1.0, t, &self.ease)?;
            a.SetDuration(ms(dur))?;
            if stroke.StartAnimation(h!("StrokeThickness"), &a).is_ok() {
                return Ok(());
            }
        }
        let _ = stroke.StopAnimation(h!("StrokeThickness"));
        s.stroke.SetStrokeThickness(t)
    }

    // The shape's outline through `points` (device px from its top left, clockwise) instead of its rounded rect: the
    // glass, the border, the rim light and the shadow follow it, as far as STRETCH_ROOM past the shape. None: back to
    // the rounded rect.
    pub fn outline(&self, s: &Shape, points: Option<&[(f32, f32)]>) -> Result<()> {
        let rim = s.rim.as_ref().map(|(_, l)| l);
        let shadow = s.shadow.borrow();
        let Some(points) = points.filter(|p| p.len() > 2) else {
            if s.bent.replace(false) {
                s.clipper.SetGeometry(&s.clip)?;
                s.stroke.SetGeometry(&s.edge)?;
                if let Some(l) = rim {
                    l.SetGeometry(&s.edge)?;
                }
                if let Some((_, f, g)) = shadow.as_ref() {
                    f.SetGeometry(g)?;
                }
                self.show(s)?;
            }
            return Ok(());
        };
        // OFF bend: the rounded rect stays
        if self.parts().off("bend") {
            return Ok(());
        }
        crate::perf::count("comp.outline");
        let path: CompositionGeometry = self.c.CreatePathGeometryWithPath(&CompositionPath::Create(&self.path(points)?)?)?.cast()?;
        // The border and the rim light on the line 0.5 px inside it, as on the rounded rect, so the clip doesn't halve them
        let n = points.len();
        let inside: Vec<(f32, f32)> = (0..n)
            .map(|i| {
                let ((ax, ay), (x, y), (bx, by)) = (points[(i + n - 1) % n], points[i], points[(i + 1) % n]);
                let (tx, ty) = (bx - ax, by - ay);
                let l = tx.hypot(ty).max(1e-3);
                (x - 0.5 * ty / l, y + 0.5 * tx / l) // clockwise, y down: (ty, -tx) points out
            })
            .collect();
        let line: CompositionGeometry = self.c.CreatePathGeometryWithPath(&CompositionPath::Create(&self.path(&inside)?)?)?.cast()?;
        s.clipper.SetGeometry(&path)?;
        s.stroke.SetGeometry(&line)?;
        if let Some(l) = rim {
            l.SetGeometry(&line)?;
        }
        if let Some((_, f, _)) = shadow.as_ref() {
            f.SetGeometry(&path)?;
        }
        // A pill's live shadow while it's bent
        if !s.bent.replace(true) {
            self.show(s)?;
        }
        Ok(())
    }

    // A closed Direct2D path through the points, as the geometry source a CompositionPath takes
    fn path(&self, points: &[(f32, f32)]) -> Result<IGeometrySource2D> {
        let mut d2d = self.d2d.borrow_mut();
        if d2d.is_none() {
            *d2d = Some(unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? });
        }
        let Some(factory) = d2d.as_ref() else { unreachable!() };
        let pts: Vec<Vector2> = points.iter().map(|&(x, y)| Vector2 { X: x, Y: y }).collect();
        let g = unsafe { factory.CreatePathGeometry()? };
        unsafe {
            let sink = g.Open()?;
            sink.BeginFigure(pts[0], D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLines(&pts[1..]);
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
        }
        Ok(Outline(g.cast()?).into())
    }
}

// A Direct2D geometry as a Windows.Graphics geometry source (what Win2D's CanvasGeometry hands the compositor)
#[implement(IGeometrySource2D, IGeometrySource2DInterop)]
struct Outline(ID2D1Geometry);

impl IGeometrySource2D_Impl for Outline_Impl {}

impl IGeometrySource2DInterop_Impl for Outline_Impl {
    fn GetGeometry(&self) -> Result<ID2D1Geometry> {
        Ok(self.0.clone())
    }
    fn TryGetGeometryUsingFactory(&self, _factory: windows_core::Ref<ID2D1Factory>) -> Result<ID2D1Geometry> {
        Err(E_NOTIMPL.into())
    }
}

// The shadow's blur and offset in device px, and the room it needs past the shape
fn shadow_pad(scale: f32) -> (f32, f32, f32) {
    let (sigma, dy) = (SHADOW_BLUR * scale, SHADOW_Y * scale);
    (sigma, dy, (3.0 * sigma + dy).ceil())
}

// Every pill with a baked shadow shows its live one, the baked images being lost (on the UI thread)
fn lose(bakes: &Mutex<Vec<Weak<Switch>>>) {
    let bakes = std::mem::take(&mut *bakes.lock().unwrap());
    for switch in bakes.iter().filter_map(Weak::upgrade) {
        switch.lost.store(true, Relaxed);
        if let Some((b, l)) = switch.back.lock().unwrap().take() {
            let _ = b.SetIsVisible(false);
            let _ = l.SetIsVisible(true);
        }
    }
}

// A lost device noticed as it happens, not at the next Comp::check: Direct3D sets `event`, and a thread-pool wait on it
// puts lose() on the UI thread (and has check drop the device and images there next)
struct Watch {
    d3d: ID3D11Device4,
    cookie: Option<u32>,
    event: HANDLE,
    wait: HANDLE,
    to: *mut Lost,
}

// What the wait's callback needs: Comp's queue, its pills with a baked shadow, the device it bakes on now and the one
// this watches (a loss queued for a device already dropped is ignored)
struct Lost {
    queue: DispatcherQueue,
    bakes: Arc<Mutex<Vec<Weak<Switch>>>>,
    device: Arc<AtomicUsize>,
    tag: usize,
}

impl Watch {
    fn new(d3d: &ID3D11Device, to: Lost) -> Result<Watch> {
        unsafe extern "system" fn removed(to: *mut std::ffi::c_void, _: bool) {
            let to = &*(to as *const Lost);
            let (bakes, device, tag) = (to.bakes.clone(), to.device.clone(), to.tag);
            let _ = to.queue.TryEnqueue(&DispatcherQueueHandler::new(move || {
                if device.compare_exchange(tag, 0, Relaxed, Relaxed).is_ok() {
                    lose(&bakes);
                }
                Ok(())
            }));
        }
        unsafe {
            let d3d: ID3D11Device4 = d3d.cast()?;
            let event = CreateEventW(None, false, false, None)?;
            // Made at once, so Drop frees what's made if the rest fails
            let mut w = Watch { d3d, cookie: None, event, wait: HANDLE::default(), to: Box::into_raw(Box::new(to)) };
            w.cookie = Some(w.d3d.RegisterDeviceRemovedEvent(event)?);
            RegisterWaitForSingleObject(&mut w.wait, event, Some(removed), Some(w.to as _), INFINITE, WT_EXECUTEONLYONCE)?;
            Ok(w)
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        unsafe {
            // INVALID_HANDLE_VALUE: waits for a callback already running, so `to` outlives it
            if !self.wait.is_invalid() {
                let _ = UnregisterWaitEx(self.wait, Some(INVALID_HANDLE_VALUE));
            }
            if let Some(c) = self.cookie {
                self.d3d.UnregisterDeviceRemoved(c);
            }
            let _ = CloseHandle(self.event);
            drop(Box::from_raw(self.to));
        }
    }
}

fn color([a, r, g, b]: [u8; 4]) -> Color {
    Color { A: a, R: r, G: g, B: b }
}

// The glass blurs the desktop, or wears Flat and why (win::blur_off), in rondell.log
fn log_blur(off: Option<&str>) {
    crate::log(&off.map_or("glass: blur".into(), |why| format!("glass: flat ({why})")));
}

// A Direct2D effect as a composition effect (what Win2D's effects hand the compositor): its CLSID, its properties in
// their index order and its sources
#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct Fx {
    id: GUID,
    props: Vec<IPropertyValue>,
    sources: Vec<IGraphicsEffectSource>,
}

const CLSID_D2D1_GAUSSIAN_BLUR: GUID = GUID::from_u128(0x1feb6d69_2fe6_4ac9_8c58_1d7f93e7a6a5);
const CLSID_D2D1_SATURATION: GUID = GUID::from_u128(0x5cb2d9cf_327d_459f_a0ce_40c0b2086bf7);
const CLSID_D2D1_2D_AFFINE_TRANSFORM: GUID = GUID::from_u128(0x6aa97485_6354_4cfc_908c_e4a74f62c96c);
const CLSID_D2D1_COMPOSITE: GUID = GUID::from_u128(0x48fc9f51_f6ac_48f1_8b58_3b28ac46f76d);

fn single(v: f32) -> Result<IPropertyValue> {
    PropertyValue::CreateSingle(v)?.cast()
}

fn uint(v: u32) -> Result<IPropertyValue> {
    PropertyValue::CreateUInt32(v)?.cast()
}

impl Fx {
    // D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION in px, _OPTIMIZATION (balanced), _BORDER_MODE: hard so a pill's rim
    // doesn't fade to clear, soft so a shadow spreads past what casts it
    fn blur(sigma: f32, hard: bool, source: IGraphicsEffectSource) -> Result<IGraphicsEffectSource> {
        Ok(Fx { id: CLSID_D2D1_GAUSSIAN_BLUR, props: vec![single(sigma)?, uint(1)?, uint(hard as u32)?], sources: vec![source] }.into())
    }
}

impl IGraphicsEffect_Impl for Fx_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(HSTRING::new())
    }
    fn SetName(&self, _name: &HSTRING) -> Result<()> {
        Ok(())
    }
}

impl IGraphicsEffectSource_Impl for Fx_Impl {}

impl IGraphicsEffectD2D1Interop_Impl for Fx_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(self.id)
    }
    // Only asked for animatable properties, and none are
    fn GetNamedPropertyMapping(&self, _name: &PCWSTR, _index: *mut u32, _mapping: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING) -> Result<()> {
        Err(E_INVALIDARG.into())
    }
    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(self.props.len() as u32)
    }
    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        self.props.get(index as usize).cloned().ok_or_else(|| E_INVALIDARG.into())
    }
    fn GetSource(&self, index: u32) -> Result<IGraphicsEffectSource> {
        self.sources.get(index as usize).cloned().ok_or_else(|| E_INVALIDARG.into())
    }
    fn GetSourceCount(&self) -> Result<u32> {
        Ok(self.sources.len() as u32)
    }
}

// Composition-only window: no GDI surface, never activated, clicks pass through
unsafe fn create_host_window() -> Result<HWND> {
    unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        // Closed from outside (taskkill without /F): Exit, and the window stays meanwhile
        if msg == windows::Win32::UI::WindowsAndMessaging::WM_CLOSE {
            crate::ask_exit();
            return LRESULT(0);
        }
        DefWindowProcW(h, msg, wp, lp)
    }
    let instance = HINSTANCE(GetModuleHandleW(None)?.0);
    let name = HSTRING::from(crate::brand::BACKDROP_CLASS);
    let class = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance, lpszClassName: PCWSTR(name.as_ptr()), ..Default::default() };
    RegisterClassW(&class);
    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_NOREDIRECTIONBITMAP,
        &name,
        w!(""),
        WS_POPUP,
        0,
        0,
        0,
        0,
        None,
        None,
        Some(instance),
        None,
    )?;
    // WS_EX_TRANSPARENT alone doesn't let clicks through to other programs' windows; it takes WS_EX_LAYERED too
    crate::win::set_click_through(hwnd, true);
    Ok(hwnd)
}

#[cfg(test)]
mod tests {
    use super::*;

    // The compositor takes every theme's glass: the backdrop's blur and saturation and the shadow's effect graph are
    // checked as their factories are made, so one it refuses fails here rather than going missing on screen. Makes a
    // hidden window and needs the desktop's compositor:
    //   cargo test glass_effects -- --ignored
    #[test]
    #[ignore]
    fn glass_effects() {
        let comp = Comp::new().unwrap();
        comp.solid.set(None); // blurred, whatever Windows' transparency effects are now (glass_flat has the other)
        for (extra, sat) in [(20.0, 1.71), (0.0, 1.1), (20.0, 1.0)] {
            comp.backdrop_fx(extra, sat).unwrap_or_else(|e| panic!("backdrop {extra} px, saturation {sat}: {e}"));
        }
        for name in ["clear", "acrylic", "liquid", "flat"] {
            assert!(comp.set_theme(Theme::parse(name, |_| None)) || name == "clear");
            for kind in [Surface::Pill, Surface::Panel, Surface::LightPanel] {
                let s = comp.shape(R::new(0.0, 0.0, 150.0, 40.0), 10_000.0, kind, 1.5).unwrap();
                comp.shadow(&s.visual, &s.clip, 1.5).unwrap_or_else(|e| panic!("shadow: {e}"));
                let (outline, _) = crate::pure::stadium(150.0, 40.0, 96);
                let bent: Vec<(f32, f32)> = outline.iter().map(|&(x, y, _)| (x + 75.0, y + 20.0 + 4.0 * (x / 75.0).powi(2))).collect();
                comp.outline(&s, Some(&bent)).unwrap_or_else(|e| panic!("outline: {e}"));
                comp.outline(&s, None).unwrap();
                comp.disc(&s, (75.0, 20.0), 40.0, [0.4, 0.3, -0.5, 0.8], 0.9).unwrap_or_else(|e| panic!("disc: {e}"));
                comp.unskew(&s).unwrap();
                let g = comp.theme.get().glass(kind, 1.5);
                assert!(s.sheen.is_some() && s.rim.is_some(), "{name}: the sheen and the rim light are made");
                assert_eq!(s.shadow.borrow().is_some(), g.shadow > 0.0, "{name}: a shadow when the theme has one");
                comp.set_kind(&s, Surface::Panel, 0).unwrap();
                comp.restyle(&s).unwrap();
                let liquid = Theme::parse("liquid", |_| None);
                comp.wear(&s, liquid).unwrap();
                assert_eq!(comp.worn(&s), Some(liquid));
                comp.unwear(&s).unwrap();
                assert_eq!(comp.worn(&s), None, "{name}: back on the theme");
                comp.remove(&s);
            }
        }
        let g = comp.ghosts(32).unwrap_or_else(|e| panic!("ghosts: {e}"));
        comp.ghosts_open(&g, 80.0, 1.5).unwrap();
        comp.ghost(&g, 3, (100.0, 100.0), [0.3, 0.2, -0.1, 0.9], 0.5).unwrap();
        comp.ghosts_hide(&g, 160).unwrap();
        comp.ghosts_hide(&g, 0).unwrap();
        assert!(comp.warned.borrow().is_empty(), "left out: {:?}", comp.warned.borrow());
    }

    // Every theme takes RONDELL_GLASS_OFF, one part at a time, without errors, and leaves out what it
    // says. Needs the desktop's compositor:
    //   cargo test glass_parts -- --ignored
    #[test]
    #[ignore]
    fn glass_parts() {
        let comp = Comp::new().unwrap();
        comp.solid.set(None); // blurred, whatever Windows' transparency effects are now (glass_flat has the other)
        let each = ["backdrop", "tint", "sat", "sheen", "rim", "border", "shadow", "bend"].map(|p| (p, GlassParts::parse(Some(p), false)));
        let shown = |v: &ShapeVisual| v.IsVisible().unwrap();
        for (what, p) in each {
            comp.set_parts(p);
            for name in ["clear", "acrylic", "liquid", "flat"] {
                comp.set_theme(Theme::parse(name, |_| None));
                for kind in [Surface::Pill, Surface::Panel, Surface::LightPanel] {
                    let at = format!("{what}, {name}, {kind:?}");
                    let s = comp.shape(R::new(0.0, 0.0, 150.0, 40.0), 10_000.0, kind, 1.5).unwrap();
                    let g = comp.theme.get().glass(kind, 1.5);
                    let (outline, _) = crate::pure::stadium(150.0, 40.0, 96);
                    let bent: Vec<(f32, f32)> = outline.iter().map(|&(x, y, _)| (x + 75.0, y + 20.0 + 4.0 * (x / 75.0).powi(2))).collect();
                    comp.outline(&s, Some(&bent)).unwrap_or_else(|e| panic!("{at}: outline: {e}"));
                    assert_eq!(s.bent.get(), what != "bend", "{at}: bent unless bend is off");
                    comp.outline(&s, None).unwrap();
                    assert!(!s.bent.get());
                    comp.disc(&s, (75.0, 20.0), 40.0, [0.4, 0.3, -0.5, 0.8], 0.9).unwrap_or_else(|e| panic!("{at}: disc: {e}"));
                    comp.unskew(&s).unwrap();
                    assert_eq!(s.sheen.is_none(), what == "sheen", "{at}: sheen");
                    assert_eq!(s.rim.is_none(), what == "rim", "{at}: rim light");
                    assert_eq!(s.shadow.borrow().is_some(), g.shadow > 0.0 && what != "shadow", "{at}: shadow");
                    assert_eq!(s.backdrop.IsVisible().unwrap(), g.frost.0 > 0.0 && what != "backdrop", "{at}: backdrop");
                    let backdrop = |s: &Shape| s.backdrop.Brush().ok().map(|b| b.cast::<windows::core::IUnknown>().unwrap());
                    assert_eq!(backdrop(&s).is_some(), what != "backdrop", "{at}: backdrop brush");
                    assert_eq!(shown(&s.outline), what != "border", "{at}: border");
                    // A hovered pill's edge, then back
                    comp.edge(&s, Some(Color { A: 0x73, R: 255, G: 255, B: 255 }), 0).unwrap();
                    comp.edge_width(&s, 2.0, 0).unwrap();
                    assert_eq!(shown(&s.outline), what != "border", "{at}: a hover edge is drawn");
                    comp.edge(&s, None, 140).unwrap();
                    comp.edge_width(&s, 1.0, 140).unwrap();
                    comp.set_kind(&s, Surface::Panel, 0).unwrap();
                    comp.restyle(&s).unwrap();
                    let liquid = Theme::parse("liquid", |_| None);
                    comp.wear(&s, liquid).unwrap();
                    assert_eq!(comp.worn(&s), Some(liquid));
                    comp.unwear(&s).unwrap();
                    assert_eq!(comp.worn(&s), None, "{at}: back on the theme");
                    comp.remove(&s);
                }
            }
        }
        assert!(comp.warned.borrow().is_empty(), "left out: {:?}", comp.warned.borrow());
    }

    // Where the desktop can't be blurred every theme's glass is Flat in the theme's own Flat values (no backdrop, Flat's
    // tint, border, sheen, rim and shadow), a named look's in that look's; blurred again, a restyle puts the theme back.
    // Needs the desktop's compositor:
    //   cargo test glass_flat -- --ignored
    #[test]
    #[ignore]
    fn glass_flat() {
        let comp = Comp::new().unwrap();
        let tint = |s: &Shape| {
            let c = s.tint.Color().unwrap();
            [c.A, c.R, c.G, c.B]
        };
        let brush = |s: &Shape| s.backdrop.Brush().is_ok_and(|b| b.cast::<windows::core::IUnknown>().is_ok());
        let own = |light: f64| move |k: &str| (k == "light" || k == "pillLight").then_some(light);
        let look = Theme::parse("liquid", |_| None).with_flat(own(24.0));
        for name in ["clear", "acrylic", "liquid", "flat"] {
            let theme = Theme::parse(name, own(18.0)).with_flat(own(18.0));
            comp.set_theme(theme);
            for kind in [Surface::Pill, Surface::Panel, Surface::LightPanel, Surface::Note] {
                let at = format!("{name}, {kind:?}");
                let g = theme.glass(kind, 1.5);
                let (worn, look_worn) = (theme.as_flat().glass(kind, 1.5), look.as_flat().glass(kind, 1.5));
                comp.solid.set(Some("effects"));
                let s = comp.shape(R::new(0.0, 0.0, 150.0, 40.0), 10_000.0, kind, 1.5).unwrap();
                assert!(!s.backdrop.IsVisible().unwrap(), "{at}: no backdrop");
                assert_eq!((tint(&s), s.border.Color().unwrap()), (worn.tint, color(worn.border)), "{at}: Flat's tint and border");
                assert!(worn.tint[0] == 255, "{at}: opaque");
                assert_eq!(s.shadow.borrow().is_some(), worn.shadow > 0.0, "{at}: shadow");
                assert_eq!(s.sheen.as_ref().map(|x| x.IsVisible().unwrap()), Some(worn.highlight > 0.0), "{at}: sheen");
                assert_eq!(s.rim.as_ref().map(|x| x.0.IsVisible().unwrap()), Some(worn.rim > 0.0), "{at}: rim light");
                assert_eq!(comp.tint_of(kind, None), color(tint(&s)), "{at}: a hovered pill glides back to it");
                // A named look: its own Flat values
                comp.wear(&s, look).unwrap();
                assert_eq!((tint(&s), comp.tint_of(kind, Some(look))), (look_worn.tint, color(look_worn.tint)), "{at}: the look's Flat");
                assert!(look_worn.tint != worn.tint, "{at}: not the theme's");
                comp.unwear(&s).unwrap();
                // Blurred again: the theme's glass as ever
                comp.solid.set(None);
                comp.restyle(&s).unwrap();
                assert_eq!((s.backdrop.IsVisible().unwrap(), brush(&s), tint(&s)), (g.frost.0 > 0.0, true, g.tint), "{at}: blurred");
                comp.solid.set(Some("effects"));
                comp.restyle(&s).unwrap();
                assert_eq!((s.backdrop.IsVisible().unwrap(), tint(&s)), (false, worn.tint), "{at}: Flat again");
                // Grown into the bar: Flat's panel
                comp.set_kind(&s, Surface::Panel, 0).unwrap();
                pump(100);
                assert_eq!(tint(&s), theme.as_flat().glass(Surface::Panel, 1.5).tint, "{at}: set_kind");
                comp.bare(&s, true, 0).unwrap();
                comp.bare(&s, false, 0).unwrap();
                comp.remove(&s);
            }
        }
        assert!(comp.warned.borrow().is_empty(), "left out: {:?}", comp.warned.borrow());
    }

    // ~`ms` of the thread's messages (the compositor commits, and its batches end, on them) and DWM frames
    fn pump(ms: u64) {
        use windows::Win32::{
            Graphics::Dwm::DwmFlush,
            UI::WindowsAndMessaging::{DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE},
        };
        let until = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        let mut msg = MSG::default();
        while std::time::Instant::now() < until {
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                let _ = DwmFlush();
            }
        }
    }

    // Which of a shape's shadows show: (baked, live)
    fn shows(s: &Shape) -> (bool, bool) {
        let baked = s.baked.borrow().as_ref().is_some_and(|b| b.sprite.IsVisible().unwrap());
        (baked, s.shadow.borrow().as_ref().is_some_and(|(l, ..)| l.IsVisible().unwrap()))
    }

    // What warm_baker takes off the first ring. Each Comp on its own thread (one dispatcher queue per thread); the
    // timed one first, so its devices are made cold: the devices, a second call, then a first pill's shape and bake after
    // them. Only a theme whose pills cast a shadow makes them.
    //   cargo test warm_baker_times -- --ignored --nocapture
    #[test]
    #[ignore]
    fn warm_baker_times() {
        use std::time::Instant;
        let fresh = |theme: &str| {
            let comp = Comp::new().unwrap();
            comp.solid.set(None);
            comp.set_theme(Theme::parse(theme, |_| None));
            comp
        };
        let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.0;
        let [cold, again, pill] = std::thread::scope(|s| {
            s.spawn(|| {
                let comp = fresh("liquid");
                let t = Instant::now();
                comp.warm_baker();
                let cold = ms(t);
                assert!(comp.baker.borrow().is_some(), "made");
                let t = Instant::now();
                comp.warm_baker();
                let again = ms(t);
                let t = Instant::now();
                let _s = comp.shape(R::new(0.0, 0.0, 150.0, 40.0), 10_000.0, Surface::Pill, 1.0).unwrap();
                [cold, again, ms(t)]
            })
            .join()
            .unwrap()
        });
        std::thread::scope(|s| {
            s.spawn(|| {
                let comp = fresh("clear");
                comp.warm_baker();
                assert!(comp.baker.borrow().is_none(), "no shadow, no devices");
            });
        });
        println!("devices cold {cold:.1} ms, again {again:.2} ms; first pill after them {pill:.1} ms");
    }

    // Every theme's pill has a baked and a live shadow: the baked one at rest, the live one while bent or while a size
    // animation runs (baked again when the newest one ends, not an older one); a panel, or a pill grown into the bar,
    // only the live one. Needs the desktop's compositor:
    //   cargo test glass_hybrid -- --ignored
    #[test]
    #[ignore]
    fn glass_hybrid() {
        let comp = Comp::new().unwrap();
        comp.solid.set(None); // blurred (glass_flat has the other)
        let (liquid, clear) = (Theme::parse("liquid", |_| None), Theme::parse("clear", |_| None));
        let key = |s: &Shape| s.baked.borrow().as_ref().map(|b| (b.key.get()[0], b.key.get()[1]));
        let (outline, _) = crate::pure::stadium(150.0, 40.0, 96);
        let bent: Vec<(f32, f32)> = outline.iter().map(|&(x, y, _)| (x + 75.0 + 16.0 * (x / 75.0).max(0.0).powi(2), y + 20.0)).collect();
        let r = |w: f32, h: f32| R::new(0.0, 0.0, w, h);
        for name in ["clear", "acrylic", "liquid", "flat"] {
            comp.set_theme(Theme::parse(name, |_| None));
            for kind in [Surface::Pill, Surface::Panel, Surface::LightPanel] {
                let at = format!("{name}, {kind:?}");
                let pill = kind == Surface::Pill;
                let s = comp.shape(r(150.0, 40.0), 10_000.0, kind, 1.5).unwrap();
                let shadow = comp.theme.get().glass(kind, 1.5).shadow > 0.0;
                let (rest, live) = ((pill && shadow, shadow && !pill), (false, shadow));
                assert_eq!((key(&s), s.shadow.borrow().is_some()), ((pill && shadow).then_some((150.0, 40.0)), shadow), "{at}: made");
                assert_eq!(shows(&s), rest, "{at}: at rest");
                comp.outline(&s, Some(&bent)).unwrap_or_else(|e| panic!("{at}: outline: {e}"));
                assert_eq!(shows(&s), live, "{at}: bent");
                comp.outline(&s, None).unwrap();
                assert_eq!(shows(&s), rest, "{at}: unbent");
                comp.rect(&s, r(46.0, 46.0), 0).unwrap();
                assert_eq!((shows(&s), key(&s)), (rest, (pill && shadow).then_some((46.0, 46.0))), "{at}: resized at once");
                comp.spring(&s, r(69.4, 69.6), Some(0.85), 380.0, 0.6, 0).unwrap();
                assert_eq!((shows(&s), key(&s)), (live, (pill && shadow).then_some((69.0, 70.0))), "{at}: springing, the image the size it goes to");
                if pill && shadow {
                    pump(900);
                    assert_eq!(shows(&s), rest, "{at}: the spring done");
                    // An older animation's end (the rect's, cut off by the spring) doesn't switch back over a newer one
                    comp.rect(&s, r(150.0, 40.0), 100).unwrap();
                    comp.spring(&s, r(40.0, 40.0), None, 600.0, 0.6, 0).unwrap();
                    pump(400);
                    assert_eq!(shows(&s), live, "{at}: the newer still runs");
                    pump(1000);
                    assert_eq!(shows(&s), rest, "{at}: the newer done");
                    // One ending while bent stays live until the bend goes
                    comp.frames(&s, &[(0.0, r(40.0, 40.0), 0.85, 0.0), (1.0, r(150.0, 40.0), 1.0, 1.0)], 300, 0).unwrap();
                    comp.outline(&s, Some(&bent)).unwrap();
                    pump(600);
                    assert_eq!(shows(&s), live, "{at}: ended bent");
                    comp.outline(&s, None).unwrap();
                    assert_eq!(shows(&s), rest, "{at}: unbent after");
                    // Frames that keep the size: no switch
                    comp.frames(&s, &[(0.0, r(150.0, 40.0), 0.85, 0.0), (1.0, r(150.0, 40.0), 1.0, 1.0)], 300, 0).unwrap();
                    assert_eq!(shows(&s), rest, "{at}: frames without a size change");
                }
                comp.fall(&s, r(40.0, 40.0), Some(0.5), 200, 0).unwrap();
                assert_eq!(shows(&s), live, "{at}: falling");
                if pill {
                    pump(500);
                    assert_eq!((shows(&s), key(&s)), (rest, shadow.then_some((40.0, 40.0))), "{at}: fallen");
                }
                comp.disc(&s, (75.0, 20.0), 40.0, [0.4, 0.3, -0.5, 0.8], 0.9).unwrap();
                comp.unskew(&s).unwrap();
                comp.wear(&s, clear).unwrap();
                assert_eq!(shows(&s), (false, false), "{at}: none in a look without one");
                comp.wear(&s, liquid).unwrap();
                assert_eq!(shows(&s), (pill, !pill), "{at}: in a look with one");
                comp.unwear(&s).unwrap();
                comp.set_kind(&s, Surface::Panel, 0).unwrap();
                assert_eq!((key(&s), shows(&s)), (None, (false, shadow)), "{at}: grown into the bar, live");
                comp.restyle(&s).unwrap();
                comp.remove(&s);
            }
        }
        assert_eq!(comp.baked.borrow().len(), 4, "one image per size: 150 × 40, 46, 69 × 70, 40");
        // Wider than its ends and their blur (2 · 20 + 6 · 22.5 + 2): one image for every width at that height
        comp.set_theme(liquid);
        let wide: Vec<Shape> = [300.0, 600.0].map(|w| comp.shape(r(w, 40.0), 10_000.0, Surface::Pill, 1.5).unwrap()).into();
        assert_eq!((comp.baked.borrow().len(), key(&wide[0]), key(&wide[1])), (5, Some((177.0, 40.0)), Some((177.0, 40.0))), "widths share an image");
        for s in &wide {
            comp.remove(s);
        }
        assert!(comp.warned.borrow().is_empty(), "left out: {:?}", comp.warned.borrow());
    }

    // A lost device: every baked pill shows its live shadow at once; a pill made after it bakes again, on a new device,
    // and an old one when it's sent to a size. Needs the desktop's compositor:
    //   cargo test glass_lost -- --ignored
    #[test]
    #[ignore]
    fn glass_lost() {
        let comp = Comp::new().unwrap();
        comp.set_theme(Theme::parse("liquid", |_| None));
        let r = R::new(0.0, 0.0, 46.0, 46.0);
        let old = comp.shape(r, 10_000.0, Surface::Pill, 1.5).unwrap();
        let springing = comp.shape(r, 10_000.0, Surface::Pill, 1.5).unwrap();
        comp.spring(&springing, R::new(0.0, 0.0, 150.0, 40.0), None, 380.0, 0.6, 0).unwrap();
        assert_eq!((shows(&old), shows(&springing)), ((true, false), (false, true)));
        let device = |c: &Comp| c.baker.borrow().as_ref().map(|(d, ..)| d.as_raw());
        let was = device(&comp);
        comp.lose.set(true);
        let new = comp.shape(r, 10_000.0, Surface::Pill, 1.5).unwrap();
        assert_eq!(shows(&old), (false, true), "the old pill goes live at once");
        assert_eq!(shows(&new), (true, false), "a new pill bakes again");
        assert!(device(&comp).is_some() && device(&comp) != was, "on a new device");
        pump(900);
        assert_eq!(shows(&springing), (false, true), "a spring ending after the loss stays live");
        comp.rect(&old, R::new(0.0, 0.0, 150.0, 40.0), 0).unwrap();
        comp.rect(&springing, R::new(0.0, 0.0, 46.0, 46.0), 0).unwrap();
        assert_eq!((shows(&old), shows(&springing)), ((true, false), (true, false)), "baked again once sent to a size");
        // The event Direct3D sets as a device goes: live at once, with no shade or rest to notice it
        let event = comp.baker.borrow().as_ref().and_then(|(.., w)| w.as_ref().map(|w| w.event)).expect("a device watch");
        unsafe { windows::Win32::System::Threading::SetEvent(event).unwrap() };
        pump(300);
        assert_eq!((shows(&old), shows(&springing), shows(&new)), ((false, true), (false, true), (false, true)), "live as the device goes");
        let was = device(&comp);
        let after = comp.shape(r, 10_000.0, Surface::Pill, 1.5).unwrap();
        assert!(shows(&after) == (true, false) && device(&comp) != was, "a pill after it bakes on a new device");
        for s in [old, springing, new, after] {
            comp.remove(&s);
        }
        assert!(comp.warned.borrow().is_empty(), "left out: {:?}", comp.warned.borrow());
    }

    // Pills with their baked shadows at rest draw what they did with only live ones: Liquid's and Flat's pills over a
    // busy backdrop window of our own, at rest and stretched, captured from the screen live only, hybrid and live only
    // again (which must match exactly). Prints how many pixels differ by more than 0, 1 and 2 levels, and the most; writes
    // <GLASS_SHOTS_DIR>/shadow-hybrid-<theme>.png, a labelled row each. Shows windows for a few seconds:
    //   GLASS_SHOTS_DIR=<dir> cargo test shadow_shots -- --ignored --nocapture
    #[test]
    #[ignore]
    fn shadow_shots() {
        use windows::Win32::{
            Foundation::{COLORREF, RECT, SIZE},
            Graphics::{
                Gdi::*,
                Imaging::{CLSID_WICImagingFactory, IWICImagingFactory},
            },
            System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED},
            UI::{
                HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
                WindowsAndMessaging::*,
            },
        };
        let Ok(dir) = std::env::var("GLASS_SHOTS_DIR") else { return };
        // Device px: the captured rect, the backdrop's room past it (the host backdrop blurs from beyond), the label margin,
        // the row the stretched pills start at
        const W: i32 = 1000;
        const H: i32 = 320;
        const AT: (i32, i32) = (80, 80);
        const ROOM: i32 = 120;
        const LABEL: i32 = 150;
        const SPLIT: usize = 155;
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        // BGR: saturated bands crossed by thin dark diagonals, a white block, a black block, fine diagonal stripes; grey
        // past the captured rect
        let paint = |x: i32, y: i32| -> [u8; 3] {
            const BANDS: [[u8; 3]; 6] = [[0, 0, 255], [0, 200, 0], [255, 0, 0], [0, 230, 255], [255, 0, 255], [255, 255, 0]];
            match x {
                _ if !(0..W).contains(&x) || !(0..H).contains(&y) => [128; 3],
                0..450 if (x + y) % 12 < 2 => BANDS[(x / 75) as usize].map(|v| v / 3),
                0..450 => BANDS[(x / 75) as usize],
                450..600 => [255; 3],
                600..750 => [0; 3],
                _ if (x + y) / 3 % 2 == 0 => [255; 3],
                _ => [120, 40, 0],
            }
        };
        unsafe extern "system" fn plain(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
            DefWindowProcW(h, msg, wp, lp)
        }
        let comp = Comp::new().unwrap();
        let (bw, bh) = (W + 2 * ROOM, H + 2 * ROOM);
        let backdrop = unsafe {
            let instance = HINSTANCE(GetModuleHandleW(None).unwrap().0);
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(plain), hInstance: instance, lpszClassName: w!("Rondell.ShadowShots"), ..Default::default() });
            let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED;
            let h =
                CreateWindowExW(ex, w!("Rondell.ShadowShots"), w!(""), WS_POPUP, AT.0 - ROOM, AT.1 - ROOM, bw, bh, None, None, Some(instance), None).unwrap();
            let (dib, bits) = crate::core::screen::dib(bw, bh).unwrap();
            for (i, p) in std::slice::from_raw_parts_mut(bits as *mut u8, (bw * bh * 4) as usize).chunks_mut(4).enumerate() {
                let (x, y) = (i as i32 % bw - ROOM, i as i32 / bw - ROOM);
                p[..3].copy_from_slice(&paint(x, y));
            }
            let (screen, mem) = (GetDC(None), CreateCompatibleDC(None));
            let old = SelectObject(mem, dib.into());
            let at = POINT { x: AT.0 - ROOM, y: AT.1 - ROOM };
            UpdateLayeredWindow(h, Some(screen), Some(&at), Some(&SIZE { cx: bw, cy: bh }), Some(mem), Some(&POINT::default()), COLORREF(0), None, ULW_OPAQUE)
                .unwrap();
            SelectObject(mem, old);
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            let _ = DeleteObject(dib.into());
            crate::win::show(h, true);
            h
        };
        crate::win::place(comp.hwnd, &RECT { left: AT.0, top: AT.1, right: AT.0 + W, bottom: AT.1 + H });
        crate::win::show(comp.hwnd, true);
        // The hovered pill pulled 16 px right, a circle pulled 16 px up (device px from their top left)
        let (wide, _) = crate::pure::stadium(150.0, 40.0, 96);
        let right: Vec<(f32, f32)> = wide.iter().map(|&(x, y, _)| (x + 75.0 + 16.0 * (x / 75.0).max(0.0).powi(2), y + 20.0)).collect();
        let (round, _) = crate::pure::stadium(46.0, 46.0, 96);
        let up: Vec<(f32, f32)> = round.iter().map(|&(x, y, _)| (x + 23.0, y + 23.0 - 16.0 * (-y / 23.0).max(0.0).powi(2))).collect();
        // No baked images, so every pill live
        let variants = [("live", false), ("hybrid", true), ("live again", false)];
        let mut failed = Vec::new();
        for theme in ["liquid", "flat"] {
            comp.set_theme(Theme::parse(theme, |_| None));
            let mut shots: Vec<Vec<u8>> = Vec::new();
            for (label, baked) in variants {
                comp.bake.set(baked);
                let pill = |r: R| comp.shape(r, 10_000.0, Surface::Pill, 1.0).unwrap();
                let mut shapes: Vec<Shape> = [75.0, 225.0, 375.0, 525.0, 675.0].map(|cx| pill(R::centered(cx, 75.0, 46.0, 46.0))).into();
                shapes.push(pill(R::centered(850.0, 75.0, 150.0, 40.0)));
                let hovered = pill(R::centered(225.0, 235.0, 150.0, 40.0));
                comp.edge(&hovered, Some(Color { A: 0x73, R: 255, G: 255, B: 255 }), 0).unwrap();
                comp.edge_width(&hovered, 2.0, 0).unwrap();
                comp.outline(&hovered, Some(&right)).unwrap();
                let pulled = pill(R::centered(525.0, 235.0, 46.0, 46.0));
                comp.outline(&pulled, Some(&up)).unwrap();
                shapes.extend([hovered, pulled]);
                for s in &shapes {
                    assert_eq!(s.baked.borrow().is_some(), baked, "{theme} {label}: baked");
                    comp.opacity(s, 1.0, 0, 0).unwrap();
                }
                pump(500);
                let shot = unsafe { crate::core::screen::grab(AT.0, AT.1, W as u32, H as u32) }.unwrap();
                for s in &shapes {
                    comp.remove(s);
                }
                // Per area (at rest, stretched): pixels differing by > 0, > 1, > 2 levels, and the most
                let row = W as usize * 4;
                let mut diff = [[0u32; 4]; 2];
                for (i, (a, b)) in shot.chunks(4).zip(shots.first().unwrap_or(&shot).chunks(4)).enumerate() {
                    let d = (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap() as u32;
                    let n = &mut diff[(i * 4 / row >= SPLIT) as usize];
                    for (k, over) in [0, 1, 2].iter().enumerate() {
                        n[k] += (d > *over) as u32;
                    }
                    n[3] = n[3].max(d);
                }
                println!("{theme} {label}: at rest {:?}, stretched {:?} (px > 0, > 1, > 2 levels, max)", diff[0], diff[1]);
                if baked && diff.iter().any(|n| n[3] > 8) {
                    failed.push(format!("{theme} {label}: differs by up to {diff:?}"));
                }
                if label == "live again" && diff.iter().any(|n| n[0] > 0) {
                    failed.push(format!("{theme} {label}: live isn't the same twice: {diff:?}"));
                }
                shots.push(shot);
            }
            // Live and hybrid under each other, labelled in a dark margin
            let (pw, ph) = (LABEL + W, 2 * H);
            unsafe {
                let (dib, bits) = crate::core::screen::dib(pw, ph).unwrap();
                let px = std::slice::from_raw_parts_mut(bits as *mut u8, (pw * ph * 4) as usize);
                px.fill(0x20);
                for (row, shot) in shots.iter().take(2).enumerate() {
                    for (y, line) in shot.chunks(W as usize * 4).enumerate() {
                        let at = ((row * H as usize + y) * pw as usize + LABEL as usize) * 4;
                        px[at..at + line.len()].copy_from_slice(line);
                    }
                }
                let mem = CreateCompatibleDC(None);
                let old = SelectObject(mem, dib.into());
                let font =
                    CreateFontW(-20, 0, 0, 0, 600, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI"));
                let old_font = SelectObject(mem, font.into());
                SetTextColor(mem, COLORREF(0xFFFFFF));
                SetBkMode(mem, TRANSPARENT);
                for (row, (label, _)) in variants.iter().take(2).enumerate() {
                    let mut text: Vec<u16> = format!("{label}\n{theme}").encode_utf16().collect();
                    let mut r = RECT { left: 12, top: row as i32 * H + 12, right: LABEL - 8, bottom: (row as i32 + 1) * H };
                    DrawTextW(mem, &mut text, &mut r, DT_LEFT | DT_NOPREFIX);
                }
                let _ = GdiFlush();
                SelectObject(mem, old_font);
                let _ = DeleteObject(font.into());
                SelectObject(mem, old);
                let _ = DeleteDC(mem);
                let rgba: Vec<u8> = px.chunks(4).flat_map(|p| [p[2], p[1], p[0], 255]).collect();
                let _ = DeleteObject(dib.into());
                let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).unwrap();
                let png = crate::core::files::thumbs::png(&wic, &rgba, pw as u32, ph as u32).unwrap();
                std::fs::write(std::path::Path::new(&dir).join(format!("shadow-hybrid-{theme}.png")), png).unwrap();
            }
        }
        crate::win::show(comp.hwnd, false);
        unsafe {
            let _ = DestroyWindow(backdrop);
            let _ = DestroyWindow(comp.hwnd);
        }
        assert!(comp.warned.borrow().is_empty(), "left out: {:?}", comp.warned.borrow());
        assert!(failed.is_empty(), "{failed:?}");
    }

    // A ring pill in a named look of its own (app.rs show_ring) is made in it: its glass dressed once, never first in the
    // theme's (Liquid: a shadow it would keep, hidden) and then again in the look's (Clear: none). Needs the desktop's
    // compositor:
    //   cargo test a_worn_shape_is_dressed_once -- --ignored
    #[test]
    #[ignore]
    fn a_worn_shape_is_dressed_once() {
        let comp = Comp::new().unwrap();
        comp.set_theme(Theme::parse("liquid", |_| None));
        let clear = Theme::parse("clear", |_| None);
        let r = R::new(0.0, 0.0, 46.0, 46.0);
        let was = comp.dressed.get();
        let s = comp.shape_wearing(r, 10_000.0, Surface::Pill, 1.5, Some(clear)).unwrap();
        assert_eq!((comp.dressed.get() - was, comp.worn(&s), s.shadow.borrow().is_none()), (1, Some(clear), true), "made in the look, once");
        let theme = comp.shape_wearing(r, 10_000.0, Surface::Pill, 1.5, None).unwrap();
        assert_eq!((comp.dressed.get() - was, comp.worn(&theme), theme.shadow.borrow().is_some()), (2, None, true), "None: the theme's");
        // (shape then wear: twice)
        let twice = comp.shape(r, 10_000.0, Surface::Pill, 1.5).unwrap();
        comp.wear(&twice, clear).unwrap();
        assert_eq!(comp.dressed.get() - was, 4);
        for s in [s, theme, twice] {
            comp.remove(&s);
        }
    }
}
