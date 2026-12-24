//! Moving text the window already painted (plan 281). The kit's page asks for
//! it, and our GPUI does it (`patches/gpui-pre.patch`): a step of the text is
//! a whole device pixel, so the letters stay the same pictures one pixel up,
//! and the window is shown again without being drawn.
//!
//! The crate's own tests can't be built outside GPUI's repository, so the
//! part of the patch that moves them is tested here.

use videorc_kit::prompter::Sliding;

pub const SLIDING: Sliding = Sliding {
    paint: |past, window, text| window.paint_sliding(past, text),
    by: |by, window| window.slide_painted(by),
};

#[cfg(test)]
mod tests {
    use gpui::{
        AtlasTextureId, AtlasTextureKind, AtlasTile, Bounds, ContentMask, Hsla, MonochromeSprite,
        PolychromeSprite, Quad, ScaledPixels, Scene, Slide, SpriteAnimationId, SubpixelSprite,
        TileId, TransformationMatrix, point, size,
    };

    fn at(x: f32, y: f32, height: f32) -> Bounds<ScaledPixels> {
        Bounds {
            origin: point(ScaledPixels(x), ScaledPixels(y)),
            size: size(ScaledPixels(10.), ScaledPixels(height)),
        }
    }

    /// The three kinds text is drawn with, painted at `y`.
    fn insert_glyphs(scene: &mut Scene, y: f32, content_mask: ContentMask<ScaledPixels>) {
        let tile = AtlasTile {
            texture_id: AtlasTextureId {
                index: 0,
                kind: AtlasTextureKind::Monochrome,
            },
            tile_id: TileId(0),
            padding: 0,
            bounds: Bounds::default(),
        };
        scene.insert_primitive(MonochromeSprite {
            order: 0,
            animation: SpriteAnimationId::NONE,
            tile,
            bounds: at(0., y, 10.),
            content_mask,
            color: Hsla::default(),
            transformation: TransformationMatrix::unit(),
        });
        scene.insert_primitive(SubpixelSprite {
            order: 0,
            pad: 0,
            tile,
            bounds: at(10., y, 10.),
            content_mask,
            color: Hsla::default(),
            transformation: TransformationMatrix::unit(),
        });
        scene.insert_primitive(PolychromeSprite {
            order: 0,
            pad: 0,
            tile,
            grayscale: false.into(),
            opacity: 1.,
            bounds: at(20., y, 10.),
            content_mask,
            corner_radii: Default::default(),
        });
    }

    /// Where each kind stands, and that all of them show inside `mask` only.
    fn tops(scene: &Scene, mask: ContentMask<ScaledPixels>) -> [Vec<f32>; 3] {
        let top = |bounds: &Bounds<ScaledPixels>, clip: &ContentMask<ScaledPixels>| {
            assert_eq!(clip.bounds, mask.bounds);
            bounds.origin.y.0
        };
        [
            scene
                .monochrome_sprites
                .iter()
                .map(|sprite| top(&sprite.bounds, &sprite.content_mask))
                .collect(),
            scene
                .subpixel_sprites
                .iter()
                .map(|sprite| top(&sprite.bounds, &sprite.content_mask))
                .collect(),
            scene
                .polychrome_sprites
                .iter()
                .map(|sprite| top(&sprite.bounds, &sprite.content_mask))
                .collect(),
        ]
    }

    #[test]
    fn painted_text_slides_as_far_as_it_was_painted() {
        let mask = ContentMask {
            bounds: Bounds {
                origin: point(ScaledPixels(0.), ScaledPixels(100.)),
                size: size(ScaledPixels(30.), ScaledPixels(100.)),
            },
        };
        let mut painted = mask;
        painted.bounds.origin.y = ScaledPixels(80.);
        painted.bounds.size.height = ScaledPixels(140.);
        let mut scene = Scene::default();
        assert!(
            !scene.slide(ScaledPixels(1.)),
            "nothing was painted to slide"
        );
        assert!(scene.push_sliding_layer(Slide::new(mask, ScaledPixels(20.))));
        // In view, waiting under it, and too far off to be kept.
        // GPUI paints a line of text in a layer of its own.
        scene.push_layer();
        insert_glyphs(&mut scene, 110., painted);
        scene.pop_layer();
        insert_glyphs(&mut scene, 205., painted);
        insert_glyphs(&mut scene, 300., painted);
        scene.pop_layer();
        // Painted over an empty part of the view: text that moves there later
        // still has to be under it.
        let veil = Quad {
            bounds: at(0., 150., 10.),
            content_mask: mask,
            ..Default::default()
        };
        scene.insert_primitive(veil);
        scene.finish();
        assert_eq!(tops(&scene, mask), [[110., 205.]; 3].map(Vec::from));
        assert!(scene.quads[0].order > scene.monochrome_sprites[0].order);

        assert!(scene.slide(ScaledPixels(-6.)));
        assert!(scene.slide(ScaledPixels(-14.)));
        assert_eq!(tops(&scene, mask), [[90., 185.]; 3].map(Vec::from));
        assert!(!scene.slide(ScaledPixels(-1.)), "more than was painted");
        assert_eq!(tops(&scene, mask), [[90., 185.]; 3].map(Vec::from));

        // Replayed for a cached view it stays where it is, and slides no more.
        let mut next = Scene::default();
        next.replay(0..scene.len(), &scene);
        next.finish();
        let [mono, subpixel, color] = tops(&next, mask);
        assert_eq!([mono, subpixel, color], [[185.]; 3].map(Vec::from));
        assert!(!next.slide(ScaledPixels(1.)));
    }
}
