use base64::{engine::general_purpose::STANDARD, Engine};
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use pdf_core::commands::CommandManager;
use pdf_core::page_images::{
    create_image_document, ImagePlacement, ImageSource, PageFilter, PageFilterCommand,
};
use pdf_core::{DocumentState, PageBox, PdfRenderer};
use std::io::Cursor;

fn image_data(name: &str, image: RgbaImage) -> ImageSource {
    let mut bytes = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(image)
        .write_to(&mut bytes, ImageFormat::Png)
        .unwrap();
    ImageSource::Data {
        name: name.into(),
        data_url: format!(
            "data:image/png;base64,{}",
            STANDARD.encode(bytes.into_inner())
        ),
    }
}

fn render(renderer: &PdfRenderer, document: &mut DocumentState, page: usize) -> RgbaImage {
    let png = renderer
        .render_page_raw(&document.to_bytes().unwrap(), page, 173, None)
        .unwrap();
    image::load_from_memory(&png).unwrap().into_rgba8()
}

#[test]
fn image_pdf_preserves_order_and_honors_each_placement() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("first.png");
    let red = Rgba([244, 0, 0, 255]);
    let blue = Rgba([0, 0, 244, 255]);
    let white = Rgba([255, 255, 255, 255]);
    RgbaImage::from_pixel(96, 48, red).save(&path).unwrap();
    let renderer = PdfRenderer::new().unwrap();

    for (placement, side, top) in [
        (ImagePlacement::Center, white, white),
        (ImagePlacement::Fit, red, white),
        (ImagePlacement::Stretch, red, red),
    ] {
        let mut document = create_image_document(
            vec![
                ImageSource::Path {
                    path: path.to_string_lossy().into_owned(),
                },
                image_data("second.png", RgbaImage::from_pixel(96, 48, blue)),
            ],
            placement,
        )
        .unwrap();
        assert_eq!(document.page_count(), 2);
        let first = render(&renderer, &mut document, 0);
        let second = render(&renderer, &mut document, 1);
        assert_eq!(*first.get_pixel(first.width() / 2, first.height() / 2), red);
        assert_eq!(
            *second.get_pixel(second.width() / 2, second.height() / 2),
            blue
        );
        assert_eq!(*first.get_pixel(10, first.height() / 2), side);
        assert_eq!(*first.get_pixel(first.width() / 2, 10), top);
    }
}

#[test]
fn threshold_round_trips_rotated_cropped_pages_and_undo() {
    let source = RgbaImage::from_fn(96, 48, |x, _| {
        if x < 48 {
            Rgba([96, 96, 96, 255])
        } else {
            Rgba([176, 176, 176, 255])
        }
    });
    let mut doc = create_image_document(
        vec![
            image_data("stripes.png", source.clone()),
            image_data("unchanged.png", source),
        ],
        ImagePlacement::Stretch,
    )
    .unwrap();
    doc.set_crop_box(&[0], Some(PageBox::new(40.0, 16.0, 510.0, 720.0)))
        .unwrap();
    doc.rotate_pages(&[0], 90).unwrap();
    let renderer = PdfRenderer::new().unwrap();
    let original = render(&renderer, &mut doc, 0);
    let other_page = render(&renderer, &mut doc, 1);
    let filter = PageFilter::Threshold {
        level: 128,
        inverted: false,
    };
    let page = doc.get_page_info(0).unwrap();
    let mut filtered = doc.clone();
    filter
        .replace_page(
            &mut filtered,
            &page,
            original.width(),
            original.height(),
            original.as_raw(),
        )
        .unwrap();
    filtered.doc.prune_objects();
    let command = PageFilterCommand::new(&doc, filtered, vec![0]);

    let mut history = CommandManager::new();
    history.execute(&mut doc, Box::new(command)).unwrap();
    let mut reopened = DocumentState::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    let threshold = render(&renderer, &mut reopened, 0);
    assert_eq!(threshold.dimensions(), original.dimensions());
    assert_eq!(reopened.get_page_info(0).unwrap().rotation, page.rotation);
    assert_eq!(reopened.get_page_info(0).unwrap().crop_box, page.crop_box);
    let x = original.width() / 2;
    for y in [original.height() / 4, original.height() * 3 / 4] {
        let expected = if original.get_pixel(x, y)[0] > 128 {
            255
        } else {
            0
        };
        assert_eq!(
            *threshold.get_pixel(x, y),
            Rgba([expected, expected, expected, 255])
        );
    }
    assert_ne!(
        threshold.get_pixel(x, original.height() / 4),
        threshold.get_pixel(x, original.height() * 3 / 4)
    );
    assert_eq!(render(&renderer, &mut reopened, 1), other_page);

    history.undo(&mut doc).unwrap();
    assert_eq!(render(&renderer, &mut doc, 0), original);
    history.redo(&mut doc).unwrap();
    assert_eq!(render(&renderer, &mut doc, 0), threshold);
}

#[test]
fn adjustable_color_filters_accept_dialog_values_and_transform_rgb() {
    use serde_json::json;

    let rgba = [96, 128, 160, 255];
    for (kind, value, expected) in [
        ("brightness", json!(20), [147, 179, 211]),
        ("contrast", json!(50), [80, 128, 176]),
        ("saturation", json!(-100), [122, 122, 122]),
        ("gamma", json!(2.0), [156, 181, 202]),
        ("sepia", json!(100), [166, 148, 115]),
        ("temperature", json!(50), [126, 128, 130]),
        ("posterize", json!(4), [85, 170, 170]),
        ("clean_background", json!(192), [128, 170, 213]),
    ] {
        let filter: PageFilter =
            serde_json::from_value(json!({ "kind": kind, "value": value })).unwrap();
        assert_eq!(
            filter.colors(1, 1, &rgba).unwrap().next(),
            Some(expected),
            "{kind}"
        );
    }
}

#[test]
fn detail_filters_treat_isolated_and_connected_pixels_differently() {
    let mut rgba = [220; 36];
    rgba[16..19].fill(100);

    let sharpen = PageFilter::Sharpen { value: 50 };
    let sharpened: Vec<_> = sharpen.colors(3, 3, &rgba).unwrap().collect();
    assert_eq!(sharpened[4], [40; 3]);
    assert_eq!(sharpened[0], [220; 3]);

    let despeckle = PageFilter::Despeckle { value: 100 };
    assert_eq!(
        despeckle.colors(3, 3, &rgba).unwrap().nth(4),
        Some([220; 3])
    );
    rgba[..3].fill(100);
    assert_eq!(
        despeckle.colors(3, 3, &rgba).unwrap().nth(4),
        Some([100; 3])
    );
}
