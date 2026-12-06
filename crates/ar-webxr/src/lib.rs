use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArDeliveryChannel {
    WebXrImmersiveAr,
    AppleQuickLook,
    AndroidSceneViewer,
    ExperimentalSlamFallback,
    Interactive3dViewer,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceArRouting {
    pub recommended_channel: ArDeliveryChannel,
    pub ios_quick_look_url: Option<String>,
    pub android_scene_viewer_intent: Option<String>,
    pub supports_webxr_hint: bool,
    pub explanation: String,
}

/// Detect recommended AR experience launch mechanism from HTTP User-Agent and asset URLs.
pub fn route_ar_delivery(
    user_agent: &str,
    glb_url: Option<&str>,
    usdz_url: Option<&str>,
    title: &str,
    cta_link: Option<&str>,
    is_splat: bool,
) -> DeviceArRouting {
    let lower = user_agent.to_ascii_lowercase();
    let is_ios = lower.contains("iphone") || lower.contains("ipad") || lower.contains("ipod");
    let is_android = lower.contains("android");
    let is_headset =
        lower.contains("quest") || lower.contains("oculus") || lower.contains("visionos");

    let ios_quick_look_url = usdz_url.map(|u| build_apple_quick_look_url(u, title, cta_link));
    let android_scene_viewer_intent =
        glb_url.map(|u| build_android_scene_viewer_intent(u, title, cta_link));

    let recommended_channel = if is_headset {
        ArDeliveryChannel::WebXrImmersiveAr
    } else if is_ios && ios_quick_look_url.is_some() && !is_splat {
        ArDeliveryChannel::AppleQuickLook
    } else if is_android && android_scene_viewer_intent.is_some() && !is_splat {
        ArDeliveryChannel::AndroidSceneViewer
    } else if is_android {
        ArDeliveryChannel::WebXrImmersiveAr
    } else if is_ios {
        ArDeliveryChannel::ExperimentalSlamFallback
    } else {
        ArDeliveryChannel::Interactive3dViewer
    };

    let explanation = match recommended_channel {
        ArDeliveryChannel::AppleQuickLook => "iOS Safari launches native Apple AR Quick Look (.usdz) via rel=\"ar\"".to_string(),
        ArDeliveryChannel::AndroidSceneViewer => "Android Chrome launches Google Scene Viewer ARCore intent (.glb) or WebXR immersive-ar".to_string(),
        ArDeliveryChannel::WebXrImmersiveAr => "Browser/headset supports native WebXR immersive-ar hit-test & spatial anchors".to_string(),
        ArDeliveryChannel::ExperimentalSlamFallback => "Device lacks native WebXR/USDZ for this asset; experimental monocular SLAM fallback available".to_string(),
        ArDeliveryChannel::Interactive3dViewer => "Desktop browser launches interactive wgpu WebGPU/WebGL2 3D viewer".to_string(),
    };

    DeviceArRouting {
        recommended_channel,
        ios_quick_look_url,
        android_scene_viewer_intent,
        supports_webxr_hint: is_android || is_headset,
        explanation,
    }
}

pub fn build_apple_quick_look_url(usdz_url: &str, title: &str, cta_link: Option<&str>) -> String {
    let encoded_title = pct_encode(title);
    if let Some(link) = cta_link {
        format!(
            "{usdz_url}#callToAction={}&checkoutTitle={encoded_title}",
            pct_encode(link)
        )
    } else {
        format!("{usdz_url}#checkoutTitle={encoded_title}")
    }
}

pub fn build_android_scene_viewer_intent(
    glb_url: &str,
    title: &str,
    cta_link: Option<&str>,
) -> String {
    let mut query = format!(
        "file={}&mode=ar_preferred&title={}",
        pct_encode(glb_url),
        pct_encode(title)
    );
    if let Some(link) = cta_link {
        query.push_str("&link=");
        query.push_str(&pct_encode(link));
    }
    format!(
        "intent://arvr.google.com/scene-viewer/1.2?{query}#Intent;scheme=https;package=com.google.android.googlequicksearchbox;action=android.intent.action.VIEW;end;"
    )
}

fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

#[cfg(target_arch = "wasm32")]
pub mod wasm_xr {
    use wasm_bindgen::prelude::*;
    use wasm_bindgen_futures::JsFuture;

    pub async fn is_immersive_ar_supported() -> bool {
        let Some(win) = web_sys::window() else {
            return false;
        };
        let Ok(xr_val) = js_sys::Reflect::get(&win.navigator(), &JsValue::from_str("xr")) else {
            return false;
        };
        if xr_val.is_undefined() || xr_val.is_null() {
            return false;
        }
        let Ok(func_val) = js_sys::Reflect::get(&xr_val, &JsValue::from_str("isSessionSupported"))
        else {
            return false;
        };
        let Some(func) = func_val.dyn_ref::<js_sys::Function>() else {
            return false;
        };
        let Ok(promise_val) = func.call1(&xr_val, &JsValue::from_str("immersive-ar")) else {
            return false;
        };
        let Ok(promise) = promise_val.dyn_into::<js_sys::Promise>() else {
            return false;
        };
        match JsFuture::from(promise).await {
            Ok(v) => v.as_bool().unwrap_or(false),
            Err(_) => false,
        }
    }

    pub async fn request_immersive_ar_session() -> Result<JsValue, JsValue> {
        let win = web_sys::window().ok_or_else(|| JsValue::from_str("no window"))?;
        let xr_val = js_sys::Reflect::get(&win.navigator(), &JsValue::from_str("xr"))?;
        if xr_val.is_undefined() || xr_val.is_null() {
            return Err(JsValue::from_str("WebXR unavailable in this browser"));
        }
        let func_val = js_sys::Reflect::get(&xr_val, &JsValue::from_str("requestSession"))?;
        let func = func_val
            .dyn_into::<js_sys::Function>()
            .map_err(|_| JsValue::from_str("navigator.xr.requestSession is not a function"))?;
        let init = js_sys::Object::new();
        let opt = js_sys::Array::of3(
            &JsValue::from_str("hit-test"),
            &JsValue::from_str("dom-overlay"),
            &JsValue::from_str("light-estimation"),
        );
        js_sys::Reflect::set(&init, &JsValue::from_str("optionalFeatures"), &opt)?;
        let promise_val = func.call2(&xr_val, &JsValue::from_str("immersive-ar"), &init)?;
        let promise: js_sys::Promise = promise_val.dyn_into()?;
        JsFuture::from(promise).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_ios_android_and_desktop_appropriately() {
        let ios = route_ar_delivery(
            "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) Safari/604.1",
            Some("https://example.com/m.glb"),
            Some("https://example.com/m.usdz"),
            "Chair",
            None,
            false,
        );
        assert_eq!(ios.recommended_channel, ArDeliveryChannel::AppleQuickLook);
        assert!(
            ios.ios_quick_look_url
                .unwrap()
                .contains("#checkoutTitle=Chair")
        );

        let android = route_ar_delivery(
            "Mozilla/5.0 (Linux; Android 15; Pixel 9) Chrome/130.0 Mobile Safari/537.36",
            Some("https://example.com/m.glb"),
            None,
            "Chair",
            None,
            false,
        );
        assert_eq!(
            android.recommended_channel,
            ArDeliveryChannel::AndroidSceneViewer
        );
        assert!(
            android
                .android_scene_viewer_intent
                .unwrap()
                .starts_with("intent://arvr.google.com/scene-viewer/1.2?")
        );

        let desktop = route_ar_delivery(
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
            Some("https://example.com/m.glb"),
            None,
            "Chair",
            None,
            false,
        );
        assert_eq!(
            desktop.recommended_channel,
            ArDeliveryChannel::Interactive3dViewer
        );
    }
}
