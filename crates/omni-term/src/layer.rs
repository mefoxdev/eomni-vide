//! The order in which a renderer draws, from the back to the front.

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layer {
    /// Images under coloured cell backgrounds.
    ImageUnderBackground,
    /// Backgrounds of cells that have one of their own.
    Background,
    ImageUnderText,
    /// Glyphs, lines and the cursor.
    Text,
    ImageOverText,
}

impl Layer {
    /// The layer of an image with this z-index of the Kitty graphics protocol.
    /// Inside a layer images go by their z-index.
    pub fn of_image(z: i32) -> Layer {
        if z < i32::MIN / 2 {
            Layer::ImageUnderBackground
        } else if z < 0 {
            Layer::ImageUnderText
        } else {
            Layer::ImageOverText
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_go_around_the_text() {
        assert_eq!(Layer::of_image(0), Layer::ImageOverText);
        assert_eq!(Layer::of_image(-1), Layer::ImageUnderText);
        assert_eq!(Layer::of_image(i32::MIN / 2), Layer::ImageUnderText);
        assert_eq!(
            Layer::of_image(i32::MIN / 2 - 1),
            Layer::ImageUnderBackground
        );
        assert!(Layer::of_image(-1) < Layer::Text);
        assert!(Layer::of_image(0) > Layer::Text);
    }
}
