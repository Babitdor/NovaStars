use std::io::Read;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::companion::Image;

fn post_image(endpoint: &str, path: &str, image: &Image) -> Result<Value, String> {
    let mut url = reqwest::Url::parse(endpoint).map_err(|_| "Invalid local perception URL.")?;
    if !crate::llm::is_loopback(&url)
        || url.scheme() != "http"
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Perception services require a local loopback HTTP endpoint.".into());
    }
    url.set_path(path);
    url.set_query(None);
    url.set_fragment(None);
    let response = reqwest::blocking::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?
        .post(url)
        .json(&json!({ "base64_image": image.data }))
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    response
        .take(8 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

// Snips go to the vision model now, so PaddleOCR is only kept as a benchmark baseline
// against the Windows engine that Alt-hover inspection still uses.
#[cfg(test)]
pub fn paddle_ocr(endpoint: &str, image: &Image) -> Result<String, String> {
    use crate::companion::MAX_CONTEXT;
    let value = post_image(endpoint, "/ocr", image)?;
    let text = value["text"]
        .as_str()
        .ok_or("PaddleOCR returned no text result.")?;
    if text.len() > MAX_CONTEXT {
        return Err("PaddleOCR returned too much text.".into());
    }
    Ok(text.trim().to_owned())
}

#[derive(Deserialize)]
struct Detection {
    bbox: [f64; 4],
    content: Option<String>,
    interactivity: bool,
}

pub struct Target {
    bounds: [u32; 4],
    label: String,
}

impl Target {
    pub fn center(&self) -> (u32, u32) {
        let [left, top, right, bottom] = self.bounds;
        ((left + right) / 2, (top + bottom) / 2)
    }
}

fn targets(value: &Value) -> Vec<Target> {
    let Some(items) = value["parsed_content_list"].as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| serde_json::from_value::<Detection>(item.clone()).ok())
        .filter(|item| item.interactivity)
        .filter_map(|item| {
            let [x, y, right, bottom] = item.bbox;
            if !item.bbox.iter().all(|value| (0.0..=1.0).contains(value))
                || x >= right
                || y >= bottom
            {
                return None;
            }
            let label = item.content.unwrap_or_else(|| "Unlabeled control".into());
            Some(Target {
                bounds: item.bbox.map(|v| (v * 10000.0).round() as u32),
                label: label
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(100)
                    .collect(),
            })
        })
        .take(48)
        .collect()
}

pub fn omni_targets(image: &Image) -> Vec<Target> {
    std::env::var("NOVA_OMNIPARSER_URL")
        .ok()
        .and_then(|endpoint| post_image(&endpoint, "/parse/", image).ok())
        .map(|value| targets(&value))
        .unwrap_or_default()
}

pub fn describe_targets(targets: &[Target]) -> String {
    targets
        .iter()
        .map(|target| {
            let (x, y) = target.center();
            format!("({x}, {y}) {}", target.label)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn target_at(targets: &[Target], x: u32, y: u32) -> Option<&Target> {
    targets
        .iter()
        .filter(|target| {
            let [left, top, right, bottom] = target.bounds;
            (left..=right).contains(&x) && (top..=bottom).contains(&y)
        })
        .min_by_key(|target| {
            let [left, top, right, bottom] = target.bounds;
            (right - left) * (bottom - top)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn omni_uses_only_valid_interactive_boxes_and_chooses_the_inner_control() {
        let data = json!({"parsed_content_list": [
            {"bbox":[0.0,0.0,0.9,0.9],"content":"large","interactivity":true},
            {"bbox":[0.1,0.1,0.3,0.3],"content":"small","interactivity":true},
            {"bbox":[-0.1,0.1,0.3,0.3],"content":"invalid","interactivity":true},
            {"bbox":[0.12,0.12,0.2,0.2],"content":"caption","interactivity":false}
        ]});
        let actual = targets(&data);
        assert_eq!(actual.len(), 2);
        assert_eq!(
            target_at(&actual, 1800, 1800).unwrap().center(),
            (2000, 2000)
        );
        assert!(target_at(&actual, 10000, 10000).is_none());
    }

    #[test]
    fn perception_never_posts_an_image_to_a_remote_service() {
        let image = Image {
            mime: "image/png".into(),
            data: String::new(),
        };
        assert!(paddle_ocr("http://example.com", &image)
            .unwrap_err()
            .contains("loopback"));
    }
}
