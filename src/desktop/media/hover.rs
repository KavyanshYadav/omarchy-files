use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
};

use gpui::{Context, ObjectFit, Render, RenderImage, Window, div, img, prelude::*, px, rgb, size};

use crate::{browser::decode_image, theme::DesktopStyle};

pub(crate) fn supports(path: &Path) -> bool {
    super::gallery_image(path) || is_svg(path) || external_format(path)
}

fn external_format(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "avif"
                    | "heic"
                    | "heif"
                    | "jxl"
                    | "jp2"
                    | "j2k"
                    | "exr"
                    | "tga"
                    | "pbm"
                    | "pgm"
                    | "ppm"
                    | "pnm"
                    | "pam"
                    | "dds"
            )
        })
}

fn external_preview(path: &Path) -> Option<image::DynamicImage> {
    let format = path.extension()?.to_str()?.to_ascii_lowercase();
    let demuxer = match format.as_str() {
        "avif" | "heic" | "heif" => "mov",
        "jxl" => "jpegxl_pipe",
        "jp2" | "j2k" => "j2k_pipe",
        "exr" => "exr_pipe",
        "tga" => "image2",
        "pbm" => "pbm_pipe",
        "pgm" => "pgm_pipe",
        "ppm" | "pnm" => "ppm_pipe",
        "pam" => "pam_pipe",
        "dds" => "dds_pipe",
        _ => return None,
    };
    let output = Command::new("timeout")
        .args([
            "--kill-after=1s",
            "3s",
            "ffmpeg",
            "-nostdin",
            "-v",
            "error",
            "-protocol_whitelist",
            "file,pipe",
            "-threads",
            "1",
            "-max_pixels",
            "67108864",
            "-f",
            demuxer,
            "-i",
        ])
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-vf",
            "scale=900:660:force_original_aspect_ratio=decrease",
            "-threads",
            "1",
            "-c:v",
            "png",
            "-f",
            "image2pipe",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    image::load_from_memory_with_format(&output.stdout, image::ImageFormat::Png).ok()
}

fn is_svg(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
}

pub(crate) struct HoverImage {
    name: String,
    image: Option<Arc<RenderImage>>,
}

impl HoverImage {
    pub(crate) fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        let svg = cx.svg_renderer();
        let task = cx.background_executor().spawn(async move {
            if is_svg(&path) {
                let mut bytes = Vec::new();
                File::open(path)
                    .ok()?
                    .take(4 * 1024 * 1024 + 1)
                    .read_to_end(&mut bytes)
                    .ok()?;
                if bytes.len() > 4 * 1024 * 1024 {
                    return None;
                }
                let tree = svg.parse_svg(&bytes).ok()?;
                return svg
                    .render_parsed(
                        &tree,
                        gpui::SvgSize::Size(size(gpui::DevicePixels(900), gpui::DevicePixels(660))),
                    )
                    .ok();
            }
            let mut pixels = decode_image(&path)
                .ok()
                .or_else(|| external_preview(&path))?
                .thumbnail(900, 660)
                .into_rgba8();
            for pixel in pixels.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
            Some(Arc::new(RenderImage::new([image::Frame::new(pixels)])))
        });
        cx.spawn(async move |this, cx| {
            let Some(image) = task.await else { return };
            let _ = this.update(cx, |preview, cx| {
                preview.image = Some(image);
                cx.notify();
            });
        })
        .detach();
        cx.on_release(|preview, cx| {
            if let Some(image) = preview.image.take() {
                cx.defer(move |cx| cx.drop_image(image, None));
            }
        })
        .detach();
        Self { name, image: None }
    }
}

impl Render for HoverImage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = cx.global::<DesktopStyle>();
        let viewport = window.viewport_size();
        div().when_some(self.image.clone(), |el, image| {
            let max_width = (f32::from(viewport.width) * 0.53).clamp(200., 490.);
            let max_height = (f32::from(viewport.height) * 0.55).clamp(145., 360.);
            let frame = image.size(0);
            let width = frame.width.0 as f32;
            let height = frame.height.0 as f32;
            let scale = (max_width / width).min(max_height / height);
            el.w(px((width * scale + 12.).max(120.)))
                .p_1p5()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(style.line))
                .bg(rgb(style.rail))
                .shadow_lg()
                .child(
                    div().w_full().flex().justify_center().child(
                        img(image)
                            .w(px(width * scale))
                            .h(px(height * scale))
                            .object_fit(ObjectFit::Contain),
                    ),
                )
                .child(
                    div()
                        .px_1()
                        .pt_1()
                        .truncate()
                        .text_size(px(11.))
                        .text_color(rgb(style.muted))
                        .child(self.name.clone()),
                )
        })
    }
}
