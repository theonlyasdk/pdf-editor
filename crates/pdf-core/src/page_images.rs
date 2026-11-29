use crate::commands::{CommandRenderEffect, DocumentCommand};
use crate::document::{CoreError, DocumentState};
use crate::types::{AnnotationDto, PageBox, PageInfo};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbaImage};
use lopdf::content::{Content, Operation};
use lopdf::{dictionary, Document, Object, ObjectId, Stream};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Cursor, Seek};

const LETTER_WIDTH: f64 = 612.0;
const LETTER_HEIGHT: f64 = 792.0;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImagePlacement {
    Center,
    Fit,
    Stretch,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ImageSource {
    Path { path: String },
    Data { name: String, data_url: String },
}

fn decode_image(source: impl BufRead + Seek) -> Result<RgbaImage, CoreError> {
    let invalid_image = |error: image::ImageError| CoreError::ValidationFailed(error.to_string());
    let reader = ImageReader::new(source).with_guessed_format()?;
    if !matches!(
        reader.format(),
        Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP)
    ) {
        return Err(CoreError::ValidationFailed(
            "Use a PNG, JPEG or WebP image.".into(),
        ));
    }
    let mut decoder = reader.into_decoder().map_err(invalid_image)?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > 100_000_000 {
        return Err(CoreError::ValidationFailed(
            "Image exceeds 100 megapixels.".into(),
        ));
    }
    let orientation = decoder.orientation().map_err(invalid_image)?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(invalid_image)?;
    image.apply_orientation(orientation);
    Ok(image.into_rgba8())
}

pub fn create_image_document(
    sources: Vec<ImageSource>,
    placement: ImagePlacement,
) -> Result<DocumentState, CoreError> {
    if sources.is_empty() {
        return Err(CoreError::InvalidOperation(
            "Drop at least one image.".into(),
        ));
    }
    let mut doc = DocumentState::new_blank(LETTER_WIDTH, LETTER_HEIGHT)?;
    for (index, source) in sources.into_iter().enumerate() {
        let (name, image) = match source {
            ImageSource::Path { path } => {
                let result = std::fs::File::open(&path)
                    .map_err(CoreError::from)
                    .and_then(|file| decode_image(std::io::BufReader::new(file)));
                (path, result)
            }
            ImageSource::Data { name, data_url } => {
                let result = crate::annotations::decode_image_base64(&data_url)
                    .and_then(|bytes| decode_image(Cursor::new(bytes)));
                (name, result)
            }
        };
        let image =
            image.map_err(|error| CoreError::ValidationFailed(format!("{name}: {error}")))?;
        // Center uses the standard 96 px/in mapping and shrinks only oversized images.
        let (width, height) = (image.width() as f64 * 0.75, image.height() as f64 * 0.75);
        let fit = (LETTER_WIDTH / width).min(LETTER_HEIGHT / height);
        let (width, height) = match placement {
            ImagePlacement::Center => (width * fit.min(1.0), height * fit.min(1.0)),
            ImagePlacement::Fit => (width * fit, height * fit),
            ImagePlacement::Stretch => (LETTER_WIDTH, LETTER_HEIGHT),
        };
        if index > 0 {
            doc.insert_blank_page(index, LETTER_WIDTH, LETTER_HEIGHT)?;
        }
        let rect = PageBox::new(
            (LETTER_WIDTH - width) / 2.0,
            (LETTER_HEIGHT - height) / 2.0,
            width,
            height,
        );
        let page = doc.get_page_info(index)?;
        let image_id = embed_rgba(&mut doc.doc, image)?;
        put_page_image(&mut doc, &page, rect, image_id)?;
    }
    Ok(doc)
}

fn image_stream(
    width: u32,
    height: u32,
    color_space: &str,
    bits: u8,
    data: Vec<u8>,
) -> Result<Stream, CoreError> {
    let mut stream = Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => i64::from(width),
            "Height" => i64::from(height),
            "ColorSpace" => color_space,
            "BitsPerComponent" => i64::from(bits),
        },
        data,
    );
    stream.compress()?;
    Ok(stream)
}

pub(crate) fn embed_rgba(doc: &mut Document, image: RgbaImage) -> Result<ObjectId, CoreError> {
    let (width, height) = image.dimensions();
    let pixels = image.as_raw().chunks_exact(4);
    let rgb = pixels
        .clone()
        .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
        .collect();
    let mut stream = image_stream(width, height, "DeviceRGB", 8, rgb)?;
    if pixels.clone().any(|pixel| pixel[3] < 255) {
        let alpha = pixels.map(|pixel| pixel[3]).collect();
        let mask = doc.add_object(image_stream(width, height, "DeviceGray", 8, alpha)?);
        stream.dict.set("SMask", mask);
    }
    Ok(doc.add_object(stream))
}

fn put_page_image(
    doc: &mut DocumentState,
    page: &PageInfo,
    rect: PageBox,
    image_id: ObjectId,
) -> Result<(), CoreError> {
    let page_id = doc.get_page_id(page.index)?;
    let origin = page.viewport_point(rect.x, rect.y + rect.height);
    let right = page.viewport_point(rect.x + rect.width, rect.y + rect.height);
    let top = page.viewport_point(rect.x, rect.y);
    let matrix = [
        right.x - origin.x,
        right.y - origin.y,
        top.x - origin.x,
        top.y - origin.y,
        origin.x,
        origin.y,
    ];
    let content = Content {
        operations: vec![
            Operation::new("q", vec![]),
            Operation::new("cm", matrix.into_iter().map(Object::from).collect()),
            Operation::new("Do", vec!["PageImage".into()]),
            Operation::new("Q", vec![]),
        ],
    };
    let content_id = doc
        .doc
        .add_object(Stream::new(dictionary! {}, content.encode()?));
    let page_dict = doc.doc.get_dictionary_mut(page_id)?;
    page_dict.set("Contents", content_id);
    page_dict.set(
        "Resources",
        dictionary! {
            "XObject" => dictionary! { "PageImage" => image_id },
        },
    );
    Ok(())
}

#[derive(Clone, Copy, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PageFilter {
    Threshold { level: u8, inverted: bool },
    Grayscale,
    Invert,
}

impl PageFilter {
    pub fn pixel(self, pixel: &[u8]) -> [u8; 3] {
        let [r, g, b] = [pixel[0], pixel[1], pixel[2]];
        let luminance =
            || ((299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b) + 500) / 1000) as u8;
        match self {
            Self::Threshold { level, inverted } => {
                [if (luminance() > level) ^ inverted {
                    255
                } else {
                    0
                }; 3]
            }
            Self::Grayscale => [luminance(); 3],
            Self::Invert => [255 - r, 255 - g, 255 - b],
        }
    }

    pub fn replace_page(
        self,
        doc: &mut DocumentState,
        page: &PageInfo,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<(), CoreError> {
        let stride = width as usize * 4;
        if stride == 0 || height == 0 || stride.checked_mul(height as usize) != Some(rgba.len()) {
            return Err(CoreError::ValidationFailed("Invalid page bitmap.".into()));
        }
        let pixels = rgba.chunks_exact(4);
        let (space, bits, data) = match self {
            Self::Threshold { .. } => {
                let stride = (width as usize).div_ceil(8);
                let mut packed = vec![0; stride * height as usize];
                for (row, bytes) in rgba.chunks_exact(width as usize * 4).enumerate() {
                    for (column, pixel) in bytes.chunks_exact(4).enumerate() {
                        if self.pixel(pixel)[0] == 255 {
                            packed[row * stride + column / 8] |= 0x80 >> (column % 8);
                        }
                    }
                }
                ("DeviceGray", 1, packed)
            }
            Self::Grayscale => (
                "DeviceGray",
                8,
                pixels.map(|pixel| self.pixel(pixel)[0]).collect(),
            ),
            Self::Invert => (
                "DeviceRGB",
                8,
                pixels.flat_map(|pixel| self.pixel(pixel)).collect(),
            ),
        };
        let page_id = doc.get_page_id(page.index)?;
        let image_id = doc
            .doc
            .add_object(image_stream(width, height, space, bits, data)?);
        put_page_image(
            doc,
            page,
            PageBox::new(0.0, 0.0, page.width, page.height),
            image_id,
        )?;
        remove_page_annotations(doc, page_id)?;
        doc.annotations.remove(&page.index);
        Ok(())
    }
}

fn dict_object_id(doc: &Document, id: ObjectId, key: &[u8]) -> Option<ObjectId> {
    doc.get_dictionary(id)
        .ok()?
        .get(key)
        .ok()?
        .as_reference()
        .ok()
}

fn remove_page_annotations(doc: &mut DocumentState, page_id: ObjectId) -> Result<(), CoreError> {
    let annotations = &mut doc.doc;
    let widgets: Vec<ObjectId> = annotations
        .get_dictionary(page_id)?
        .get_deref(b"Annots", annotations)
        .ok()
        .and_then(|annots| annots.as_array().ok())
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.as_reference().ok())
        .filter(|&id| {
            annotations
                .get_dictionary(id)
                .ok()
                .and_then(|dict| dict.get(b"Subtype").ok())
                .and_then(|kind| kind.as_name().ok())
                == Some(b"Widget")
        })
        .collect();
    annotations.get_dictionary_mut(page_id)?.remove(b"Annots");
    if widgets.is_empty() {
        return Ok(());
    }

    let mut removed_fields = HashSet::new();
    for mut field in widgets {
        while removed_fields.insert(field) {
            let Some(parent) = dict_object_id(annotations, field, b"Parent") else {
                break;
            };
            if remove_array_reference(annotations, parent, b"Kids", &HashSet::from([field])) {
                break;
            }
            field = parent;
        }
    }
    let root = annotations.trailer.get(b"Root")?.as_reference()?;
    if let Some(form) = dict_object_id(annotations, root, b"AcroForm") {
        remove_array_reference(annotations, form, b"Fields", &removed_fields);
        remove_array_reference(annotations, form, b"CO", &removed_fields);
    } else if let Ok(form) = annotations
        .get_dictionary_mut(root)?
        .get_mut(b"AcroForm")
        .and_then(Object::as_dict_mut)
    {
        for key in [b"Fields".as_slice(), b"CO"] {
            if let Ok(fields) = form.get_mut(key).and_then(Object::as_array_mut) {
                fields.retain(|entry| {
                    !entry
                        .as_reference()
                        .is_ok_and(|id| removed_fields.contains(&id))
                });
            }
        }
    }
    Ok(())
}

fn remove_array_reference(
    doc: &mut Document,
    id: ObjectId,
    key: &[u8],
    removed: &HashSet<ObjectId>,
) -> bool {
    let Ok(mut fields) = doc
        .get_dictionary(id)
        .and_then(|dict| dict.get_deref(key, doc))
        .and_then(Object::as_array)
        .cloned()
    else {
        return false;
    };
    fields.retain(|entry| !entry.as_reference().is_ok_and(|id| removed.contains(&id)));
    let has_fields = !fields.is_empty();
    if let Ok(dict) = doc.get_dictionary_mut(id) {
        dict.set(key.to_vec(), fields);
    }
    has_fields
}

pub struct PageFilterCommand {
    pages: Vec<usize>,
    objects: Vec<(ObjectId, Option<Object>)>,
    annotations: HashMap<usize, Vec<AnnotationDto>>,
    max_id: u32,
}

impl PageFilterCommand {
    pub fn new(original: &DocumentState, filtered: DocumentState, pages: Vec<usize>) -> Self {
        // Keep only changed objects in history, including any streams pruned from the filtered PDF.
        let mut objects: Vec<_> = original
            .doc
            .objects
            .keys()
            .filter(|id| !filtered.doc.objects.contains_key(id))
            .map(|&id| (id, None))
            .collect();
        objects.extend(
            filtered
                .doc
                .objects
                .into_iter()
                .filter(|(id, object)| original.doc.objects.get(id) != Some(object))
                .map(|(id, object)| (id, Some(object))),
        );
        Self {
            pages,
            objects,
            annotations: HashMap::new(),
            max_id: filtered.doc.max_id,
        }
    }

    fn swap(&mut self, doc: &mut DocumentState) {
        for (id, previous) in &mut self.objects {
            *previous = match previous.take() {
                Some(object) => doc.doc.objects.insert(*id, object),
                None => doc.doc.objects.remove(id),
            };
        }
        doc.doc.max_id = doc.doc.max_id.max(self.max_id);
        for &page in &self.pages {
            let previous = self.annotations.remove(&page);
            let current = match previous {
                Some(annotations) => doc.annotations.insert(page, annotations),
                None => doc.annotations.remove(&page),
            };
            if let Some(annotations) = current {
                self.annotations.insert(page, annotations);
            }
        }
    }
}

impl DocumentCommand for PageFilterCommand {
    fn execute(&mut self, doc: &mut DocumentState) -> Result<(), CoreError> {
        self.swap(doc);
        Ok(())
    }

    fn undo(&mut self, doc: &mut DocumentState) -> Result<(), CoreError> {
        self.swap(doc);
        Ok(())
    }

    fn description(&self) -> String {
        "Apply page filter".into()
    }

    fn render_effect(&self) -> CommandRenderEffect {
        CommandRenderEffect::Pages(self.pages.clone())
    }
}
