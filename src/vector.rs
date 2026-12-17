//! Vector paths and shapes: the geometry of paths (Pen, Paths panel), their
//! rasterization, the shape layers' content, and the tracing of a
//! selection into a path.

pub mod geom;
pub mod raster;
pub mod shape;
pub mod trace;
pub mod figures;
pub mod path_edit;
pub mod cut;
pub mod outline;
pub mod fitting;
pub mod copies;
pub mod image_trace;
pub mod stroke_gradient;

pub use geom::{Anchor, Bounds, Path, PathOp, Pt, SubPath, pt};
pub use raster::{Cap, Join};
pub use shape::{Align, Custom, Live, Paint, Shape, ShapeKind, ShapeStroke};
pub use stroke_gradient::StrokeGradient;
