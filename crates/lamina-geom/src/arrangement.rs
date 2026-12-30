//! Planar arrangement of closed shapes for the Shape Builder (Req 11).
//!
//! The operands are divided into the distinct faces of their overlay (every region covered by
//! the same set of operands, restricted to the union). [`Arrangement::face_at`] finds the face
//! under a point, and [`Arrangement::result`] merges or removes chosen faces.

use kurbo::{BezPath, Point, Shape as _};

use crate::boolean::{boolean_shapes, BoolOp, FillRule};
use crate::{to_bez_path, SubPath};

/// One face: an outer contour followed by its holes.
type Face = Vec<SubPath>;

/// The faces of a set of overlapping shapes.
#[derive(Clone, Debug)]
pub struct Arrangement {
    faces: Vec<Face>,
    outlines: Vec<Vec<BezPath>>,
}

impl Arrangement {
    /// Divide `operands` into faces. Operands with no fillable area contribute nothing.
    pub fn new(operands: &[Vec<SubPath>], rule: FillRule) -> Self {
        let faces = if operands.is_empty() { Vec::new() } else { boolean_shapes(operands, BoolOp::Divide, rule) };
        let outlines = faces.iter().map(|f| f.iter().map(to_bez_path).collect()).collect();
        Self { faces, outlines }
    }

    pub fn face_count(&self) -> usize {
        self.faces.len()
    }

    /// The sub-paths of face `i` (outer contour then holes).
    pub fn face(&self, i: usize) -> Option<&[SubPath]> {
        self.faces.get(i).map(Vec::as_slice)
    }

    /// Index of the face containing `p`. Points on a hole or outside every face give `None`.
    pub fn face_at(&self, p: Point) -> Option<usize> {
        if !(p.x.is_finite() && p.y.is_finite()) {
            return None;
        }
        // A point is inside a face when an odd number of its contours enclose it.
        self.outlines.iter().position(|contours| contours.iter().filter(|c| c.winding(p) != 0).count() % 2 == 1)
    }

    /// The faces left after merging `merge` into one shape and dropping `remove`.
    ///
    /// Faces in neither list keep their place. The merged faces are united and take the place of
    /// the first merged face, as one compound shape. Indices out of range are ignored, and a
    /// face listed in both lists is removed.
    pub fn result(&self, merge: &[usize], remove: &[usize]) -> Vec<Vec<SubPath>> {
        let valid = |i: &usize| *i < self.faces.len() && !remove.contains(i);
        let mut merge: Vec<usize> = merge.iter().copied().filter(valid).collect();
        merge.sort_unstable();
        merge.dedup();
        let merged: Vec<SubPath> = if merge.len() > 1 {
            let ops: Vec<Vec<SubPath>> = merge.iter().map(|i| self.faces[*i].clone()).collect();
            boolean_shapes(&ops, BoolOp::Union, FillRule::NonZero).into_iter().flatten().collect()
        } else {
            Vec::new()
        };
        let first = merge.first().copied();
        let mut out = Vec::new();
        for (i, face) in self.faces.iter().enumerate() {
            if remove.contains(&i) {
                continue;
            }
            if merge.len() > 1 && merge.contains(&i) {
                if Some(i) == first && !merged.is_empty() {
                    out.push(merged.clone());
                }
                continue;
            }
            out.push(face.clone());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boolean::filled_area;
    use crate::primitives;
    use kurbo::Rect;

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<SubPath> {
        vec![primitives::rectangle(Rect::new(x0, y0, x1, y1))]
    }

    fn area(shapes: &[Vec<SubPath>]) -> f64 {
        shapes.iter().map(|s| filled_area(s, FillRule::NonZero)).sum()
    }

    fn two() -> Arrangement {
        Arrangement::new(&[rect(0.0, 0.0, 10.0, 10.0), rect(5.0, 5.0, 15.0, 15.0)], FillRule::NonZero)
    }

    #[test]
    fn overlapping_rects_make_three_faces_and_lookup_finds_each() {
        let a = two();
        assert_eq!(a.face_count(), 3);
        let ids = [Point::new(2.0, 2.0), Point::new(7.0, 7.0), Point::new(12.0, 12.0)].map(|p| a.face_at(p));
        assert!(ids.iter().all(Option::is_some));
        assert!(ids[0] != ids[1] && ids[1] != ids[2] && ids[0] != ids[2]);
        assert_eq!(a.face_at(Point::new(-1.0, -1.0)), None);
        assert_eq!(a.face_at(Point::new(f64::NAN, 1.0)), None);
        assert_eq!(a.face_at(Point::new(12.0, 2.0)), None);
    }

    #[test]
    fn hole_is_not_part_of_its_face() {
        let a = Arrangement::new(&[rect(0.0, 0.0, 10.0, 10.0), rect(4.0, 4.0, 6.0, 6.0)], FillRule::NonZero);
        assert_eq!(a.face_count(), 2);
        let inner = a.face_at(Point::new(5.0, 5.0)).unwrap();
        let ring = a.face_at(Point::new(1.0, 1.0)).unwrap();
        assert_ne!(inner, ring);
    }

    #[test]
    fn merge_unites_and_remove_drops_faces() {
        let a = two();
        let (f0, f1, f2) = (
            a.face_at(Point::new(2.0, 2.0)).unwrap(),
            a.face_at(Point::new(7.0, 7.0)).unwrap(),
            a.face_at(Point::new(12.0, 12.0)).unwrap(),
        );
        let merged = a.result(&[f0, f1], &[]);
        assert_eq!(merged.len(), 2);
        assert!((area(&merged) - 175.0).abs() < 1e-6);
        let removed = a.result(&[], &[f1]);
        assert_eq!(removed.len(), 2);
        assert!((area(&removed) - 150.0).abs() < 1e-6);
        // Removing wins over merging; a single merged face is left alone.
        assert_eq!(a.result(&[f0, f1], &[f1]).len(), 2);
        assert_eq!(a.result(&[f2], &[]).len(), 3);
        assert_eq!(a.result(&[99], &[99]).len(), 3);
    }

    #[test]
    fn empty_input_has_no_faces() {
        assert_eq!(Arrangement::new(&[], FillRule::NonZero).face_count(), 0);
    }
}
