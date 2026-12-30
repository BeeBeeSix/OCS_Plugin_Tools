//! The points of a spline's curve, for S2P (after SplineTo3DPoly.lsp).
//!
//! A spline drawn through fit points is kept as its fit points (the host works the curve out
//! from them), so it has no control points to read. Both kinds are evaluated here the way the
//! host draws them: a spline with control points as a NURBS (de Boor, weights honoured), a fit
//! spline as a cubic through the fit points with the chord / centripetal / uniform parameter of
//! the spline and its end tangents, or the natural end condition when it has none.
//!
//! Two ways to place the vertices, as in the lisp: a distance along the curve between vertices,
//! or 0 for "automatic": adaptive subdivision on chord height (0.08 % of the size) and a 3.6
//! degree tangent turn, with the straight stretches thinned out.

use ocs_plugin_api::host::document::entities::Spline;
use std::rc::Rc;

type P3 = [f64; 3];

fn sub(a: P3, b: P3) -> P3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: P3, b: P3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: P3, b: P3) -> P3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn len(a: P3) -> f64 {
    dot(a, a).sqrt()
}

fn unit(a: P3) -> P3 {
    let l = len(a);
    if l > 1e-12 {
        [a[0] / l, a[1] / l, a[2] / l]
    } else {
        [0.0; 3]
    }
}

/// Distance from `p` to the line through `a` and `b`.
fn chord_dist(p: P3, a: P3, b: P3) -> f64 {
    let u = sub(b, a);
    let l = len(u);
    if l < 1e-9 {
        len(sub(p, a))
    } else {
        len(cross(sub(p, a), u)) / l
    }
}

/// A curve over `lo..=hi`, cut into smooth pieces at `cuts`.
struct Curve {
    lo: f64,
    hi: f64,
    cuts: Vec<f64>,
    point: Box<dyn Fn(f64) -> P3>,
    tangent: Box<dyn Fn(f64) -> P3>,
}

// ---- NURBS ---------------------------------------------------------------------------------

struct Nurbs {
    degree: usize,
    ctrl: Vec<P3>,
    w: Vec<f64>,
    knots: Vec<f64>,
    lo: f64,
    hi: f64,
}

impl Nurbs {
    fn point(&self, t: f64) -> P3 {
        let t = t.clamp(self.lo, self.hi);
        let (n, degree) = (self.ctrl.len(), self.degree);
        let mut k = degree;
        while k < n - 1 && t >= self.knots[k + 1] {
            k += 1;
        }
        let mut d: Vec<[f64; 4]> = (0..=degree)
            .map(|j| {
                let i = j + k - degree;
                let (c, w) = (self.ctrl[i], self.w[i]);
                [c[0] * w, c[1] * w, c[2] * w, w]
            })
            .collect();
        for r in 1..=degree {
            for j in (r..=degree).rev() {
                let i = j + k - degree;
                let den = self.knots[i + degree + 1 - r] - self.knots[i];
                let a = if den.abs() < 1e-15 { 0.0 } else { (t - self.knots[i]) / den };
                for c in 0..4 {
                    d[j][c] = (1.0 - a) * d[j - 1][c] + a * d[j][c];
                }
            }
        }
        let h = d[degree];
        let hw = if h[3].abs() < 1e-15 { 1.0 } else { h[3] };
        [h[0] / hw, h[1] / hw, h[2] / hw]
    }

    fn tangent(&self, t: f64) -> P3 {
        let eps = (self.hi - self.lo) * 1e-6;
        sub(self.point((t + eps).min(self.hi)), self.point((t - eps).max(self.lo)))
    }
}

fn nurbs_curve(s: &Spline) -> Option<Curve> {
    let degree = s.degree.max(1) as usize;
    let n = s.control_points.len();
    if n <= degree || s.knots.len() != n + degree + 1 {
        return None;
    }
    let ctrl: Vec<P3> = s.control_points.iter().map(|p| [p.x, p.y, p.z]).collect();
    let w: Vec<f64> = if s.weights.len() == n {
        s.weights.iter().map(|w| if w.abs() < 1e-12 { 1.0 } else { *w }).collect()
    } else {
        vec![1.0; n]
    };
    let (lo, hi) = (s.knots[degree], s.knots[n]);
    if hi <= lo {
        return None;
    }
    let mut cuts: Vec<f64> = s.knots[degree..=n].to_vec();
    cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-12);
    let nurbs = Rc::new(Nurbs { degree, ctrl, w, knots: s.knots.clone(), lo, hi });
    let (a, b) = (nurbs.clone(), nurbs);
    Some(Curve { lo, hi, cuts, point: Box::new(move |t| a.point(t)), tangent: Box::new(move |t| b.tangent(t)) })
}

// ---- fit-point splines -----------------------------------------------------------------------

struct Fit {
    p: Vec<P3>,
    h: Vec<f64>,
    slopes: [Vec<f64>; 3],
}

impl Fit {
    /// The curve at `u` (segment number plus the fraction along it), or its derivative.
    fn eval(&self, u: f64, deriv: bool) -> P3 {
        let m = self.p.len() - 1;
        let i = (u.floor().max(0.0) as usize).min(m - 1);
        let u = (u - i as f64).clamp(0.0, 1.0);
        let (u2, u3) = (u * u, u * u * u);
        let (h00, h10, h01, h11) = if deriv {
            (6.0 * u2 - 6.0 * u, 3.0 * u2 - 4.0 * u + 1.0, -6.0 * u2 + 6.0 * u, 3.0 * u2 - 2.0 * u)
        } else {
            (2.0 * u3 - 3.0 * u2 + 1.0, u3 - 2.0 * u2 + u, -2.0 * u3 + 3.0 * u2, u3 - u2)
        };
        let mut q = [0.0; 3];
        for k in 0..3 {
            q[k] = h00 * self.p[i][k]
                + h10 * self.slopes[k][i] * self.h[i]
                + h01 * self.p[i + 1][k]
                + h11 * self.slopes[k][i + 1] * self.h[i];
        }
        q
    }
}

/// Slopes dP/dt at the fit points (the C2 system: clamped to the stored tangents, else natural).
fn fit_slopes(s: &Spline, p: &[P3]) -> Option<(Vec<f64>, [Vec<f64>; 3])> {
    let n = p.len();
    if n < 2 {
        return None;
    }
    let mut t = vec![0.0f64; n];
    for i in 1..n {
        let d = len(sub(p[i], p[i - 1])).max(1e-9);
        t[i] = t[i - 1]
            + match s.knot_parameterization {
                2 => 1.0,
                1 => d.sqrt(),
                _ => d,
            };
    }
    let h: Vec<f64> = (0..n - 1).map(|i| (t[i + 1] - t[i]).max(1e-9)).collect();
    let tangent = |v: &ocs_plugin_api::host::document::types::Vector3| {
        (v.x * v.x + v.y * v.y + v.z * v.z > 1e-18).then_some([v.x, v.y, v.z])
    };
    let (begin, end) = (tangent(&s.begin_tangent), tangent(&s.end_tangent));
    let mut slopes = [vec![0.0; n], vec![0.0; n], vec![0.0; n]];
    for k in 0..3 {
        let seg = |i: usize| (p[i + 1][k] - p[i][k]) / h[i];
        let (mut a, mut b, mut c, mut d) = (vec![0.0; n], vec![0.0; n], vec![0.0; n], vec![0.0; n]);
        match begin {
            Some(bt) => {
                b[0] = 1.0;
                d[0] = bt[k];
            }
            None => {
                b[0] = 2.0;
                c[0] = 1.0;
                d[0] = 3.0 * seg(0);
            }
        }
        for i in 1..n - 1 {
            a[i] = h[i];
            b[i] = 2.0 * (h[i - 1] + h[i]);
            c[i] = h[i - 1];
            d[i] = 3.0 * (h[i] * seg(i - 1) + h[i - 1] * seg(i));
        }
        match end {
            Some(et) => {
                b[n - 1] = 1.0;
                d[n - 1] = et[k];
            }
            None => {
                a[n - 1] = 1.0;
                b[n - 1] = 2.0;
                d[n - 1] = 3.0 * seg(n - 2);
            }
        }
        for i in 1..n {
            let m = a[i] / b[i - 1];
            b[i] -= m * c[i - 1];
            d[i] -= m * d[i - 1];
        }
        d[n - 1] /= b[n - 1];
        for i in (0..n - 1).rev() {
            d[i] = (d[i] - c[i] * d[i + 1]) / b[i];
        }
        slopes[k] = d;
    }
    Some((h, slopes))
}

fn fit_curve(s: &Spline) -> Option<Curve> {
    let p: Vec<P3> = s.fit_points.iter().map(|q| [q.x, q.y, q.z]).collect();
    if p.len() < 2 {
        return None;
    }
    let m = p.len() - 1;
    let (h, slopes) = if p.len() == 2 {
        // Two points: a straight line.
        (vec![1.0], [vec![p[1][0] - p[0][0]; 2], vec![p[1][1] - p[0][1]; 2], vec![p[1][2] - p[0][2]; 2]])
    } else {
        fit_slopes(s, &p)?
    };
    let fit = Rc::new(Fit { p, h, slopes });
    let (a, b) = (fit.clone(), fit);
    Some(Curve {
        lo: 0.0,
        hi: m as f64,
        cuts: (0..=m).map(|i| i as f64).collect(),
        point: Box::new(move |u| a.eval(u, false)),
        tangent: Box::new(move |u| b.eval(u, true)),
    })
}

fn curve_of(s: &Spline) -> Option<Curve> {
    if s.flags.periodic || s.flags.closed {
        return None;
    }
    let degree = s.degree.max(1) as usize;
    // The host's rule: fit points and (almost) no control points means a fit spline.
    if !s.fit_points.is_empty() && s.control_points.len() <= degree {
        fit_curve(s)
    } else {
        nurbs_curve(s)
    }
}

// ---- walking the curve by distance -------------------------------------------------------------

/// Parameters, points and running length along the curve, fine enough to measure and to find
/// the parameter at a distance.
struct Table {
    u: Vec<f64>,
    p: Vec<P3>,
    cum: Vec<f64>,
}

impl Table {
    fn build(c: &Curve) -> Table {
        // A tangent turn of a quarter of a degree: the length comes out to better than 1e-6.
        const FINE: f64 = 0.25 * std::f64::consts::PI / 180.0;
        fn go(c: &Curve, t0: f64, t1: f64, depth: u32, out: &mut Vec<(f64, P3)>) {
            let (ta, tb) = (unit((c.tangent)(t0)), unit((c.tangent)(t1)));
            let chord = unit(sub((c.point)(t1), (c.point)(t0)));
            let turn = dot(ta, tb).clamp(-1.0, 1.0).acos().max(dot(ta, chord).clamp(-1.0, 1.0).acos() * 2.0);
            if depth < 12 && turn > FINE {
                let m = 0.5 * (t0 + t1);
                go(c, t0, m, depth + 1, out);
                go(c, m, t1, depth + 1, out);
            } else {
                out.push((t1, (c.point)(t1)));
            }
        }
        let mut pts: Vec<(f64, P3)> = vec![(c.cuts[0], (c.point)(c.cuts[0]))];
        for w in c.cuts.windows(2) {
            go(c, w[0], w[1], 0, &mut pts);
        }
        let (mut u, mut p, mut cum) = (Vec::new(), Vec::new(), Vec::new());
        for (t, q) in pts {
            if let Some(last) = p.last() {
                let d = len(sub(q, *last));
                if d < 1e-13 {
                    continue;
                }
                cum.push(cum[cum.len() - 1] + d);
            } else {
                cum.push(0.0);
            }
            u.push(t);
            p.push(q);
        }
        Table { u, p, cum }
    }

    fn total(&self) -> f64 {
        self.cum.last().copied().unwrap_or(0.0)
    }

    /// The curve parameter at the distance `s` from the start.
    fn u_at(&self, s: f64) -> f64 {
        let s = s.clamp(0.0, self.total());
        let i = self.cum.partition_point(|c| *c < s).clamp(1, self.cum.len() - 1);
        let (c0, c1) = (self.cum[i - 1], self.cum[i]);
        let f = if c1 > c0 { (s - c0) / (c1 - c0) } else { 0.0 };
        self.u[i - 1] + f * (self.u[i] - self.u[i - 1])
    }

    /// Size of the curve's bounding box (its diagonal).
    fn diagonal(&self) -> f64 {
        let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
        for p in &self.p {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        len(sub(hi, lo))
    }
}

/// Vertices a given distance apart along the curve, ending on the curve's end.
fn evenly(c: &Curve, t: &Table, spacing: f64) -> Vec<P3> {
    let total = t.total();
    let mut pts = Vec::new();
    let mut k = 0.0;
    while k * spacing <= total + 1e-9 {
        pts.push((c.point)(t.u_at(k * spacing)));
        k += 1.0;
    }
    let end = (c.point)(c.hi);
    if pts.last().map_or(true, |l| len(sub(*l, end)) > 1e-5) {
        pts.push(end);
    }
    pts
}

/// The lisp's automatic mode: split on chord height and tangent turn, then thin the straight
/// stretches.
fn automatic(c: &Curve, t: &Table) -> Vec<P3> {
    let total = t.total();
    let diag = if t.diagonal() < 1e-6 { total } else { t.diagonal() };
    let tol = (1e-4f64).max(0.0008 * diag.max(total));
    let cos_tol = 0.9980;
    let initial = (24.0f64).max((120.0f64).min((10.0 + total / (1.0f64).max(diag / 40.0)).trunc())) as usize;
    let step = total / initial as f64;

    let at = |s: f64| (c.point)(t.u_at(s));
    let tan = |s: f64| unit((c.tangent)(t.u_at(s)));
    fn seg(at: &dyn Fn(f64) -> P3, tan: &dyn Fn(f64) -> P3, sa: f64, sb: f64, pa: P3, pb: P3, tol: f64, cos_tol: f64, depth: u32, out: &mut Vec<P3>) {
        if depth >= 7 {
            out.push(pb);
            return;
        }
        let sm = 0.5 * (sa + sb);
        let pm = at(sm);
        let h = chord_dist(pm, pa, pb);
        let (ta, tb, tm) = (tan(sa), tan(sb), tan(sm));
        let min_cos = dot(ta, tb).min(dot(ta, tm)).min(dot(tm, tb));
        if h > tol || min_cos < cos_tol {
            seg(at, tan, sa, sm, pa, pm, tol, cos_tol, depth + 1, out);
            seg(at, tan, sm, sb, pm, pb, tol, cos_tol, depth + 1, out);
        } else {
            out.push(pb);
        }
    }
    let mut pts = vec![(c.point)(c.lo)];
    for i in 0..initial {
        let (s0, last) = (i as f64 * step, i + 1 == initial);
        let s1 = if last { total } else { (i + 1) as f64 * step };
        let p0 = at(s0);
        let p1 = if last { (c.point)(c.hi) } else { at(s1) };
        seg(&at, &tan, s0, s1, p0, p1, tol, cos_tol, 0, &mut pts);
    }
    weed(pts, tol)
}

/// Drop vertices that sit on a straight stretch (as the lisp does).
fn weed(pts: Vec<P3>, tol: f64) -> Vec<P3> {
    if pts.len() < 3 {
        return pts;
    }
    let mut res = vec![pts[0]];
    let mut p0 = pts[0];
    let mut rest = &pts[1..];
    while rest.len() > 1 {
        let (p1, p2) = (rest[0], rest[1]);
        let (u1, u2) = (unit(sub(p1, p0)), unit(sub(p2, p1)));
        if chord_dist(p1, p0, p2) < 0.35 * tol && dot(u1, u2) > 0.9998 {
            rest = &rest[1..];
        } else {
            res.push(p1);
            p0 = p1;
            rest = &rest[1..];
        }
    }
    if let Some(last) = rest.first() {
        res.push(*last);
    }
    res
}

/// The vertices of a polyline for the spline: `spacing` apart along the curve, or - when it is
/// 0 or less - as many as the curvature needs. `None` for a spline this cannot follow (periodic
/// or closed ones, or one with no usable data).
pub fn spline_points(s: &Spline, spacing: f64) -> Option<Vec<[f64; 3]>> {
    let c = curve_of(s)?;
    let t = Table::build(&c);
    if t.total() < 1e-6 {
        return None;
    }
    let pts = if spacing > 0.0 { evenly(&c, &t, spacing) } else { automatic(&c, &t) };
    (pts.len() >= 2).then_some(pts)
}

/// Length of the spline's curve (used by the tests).
#[cfg(test)]
pub fn spline_length(s: &Spline) -> Option<f64> {
    let c = curve_of(s)?;
    Some(Table::build(&c).total())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocs_plugin_api::host::document::types::Vector3;

    fn v(x: f64, y: f64, z: f64) -> Vector3 {
        Vector3::new(x, y, z)
    }

    fn quarter_circle() -> Spline {
        let mut s = Spline::from_control_points(2, vec![v(1.0, 0.0, 0.0), v(1.0, 1.0, 0.0), v(0.0, 1.0, 0.0)]);
        s.knots = vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0];
        s.weights = vec![1.0, std::f64::consts::FRAC_1_SQRT_2, 1.0];
        s
    }

    fn dist_to_polyline(p: P3, line: &[P3]) -> f64 {
        line.windows(2)
            .map(|w| {
                let (a, b) = (w[0], w[1]);
                let ab = sub(b, a);
                let t = (dot(sub(p, a), ab) / dot(ab, ab).max(1e-18)).clamp(0.0, 1.0);
                len(sub(p, [a[0] + t * ab[0], a[1] + t * ab[1], a[2] + t * ab[2]]))
            })
            .fold(f64::MAX, f64::min)
    }

    /// A quadratic Bezier through (0,0), (1,2), (2,0) is y = 2x - x^2 exactly.
    #[test]
    fn a_quadratic_curve_is_followed_exactly() {
        let mut s = Spline::from_control_points(2, vec![v(0.0, 0.0, 0.0), v(1.0, 2.0, 0.0), v(2.0, 0.0, 0.0)]);
        s.knots = vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0];
        let pts = spline_points(&s, 0.0).expect("points");
        assert_eq!(pts[0], [0.0, 0.0, 0.0]);
        let last = pts[pts.len() - 1];
        assert!((last[0] - 2.0).abs() < 1e-9 && last[1].abs() < 1e-9);
        assert!(pts.len() > 6, "{} points", pts.len());
        for p in &pts {
            assert!((p[1] - (2.0 * p[0] - p[0] * p[0])).abs() < 1e-9, "{p:?}");
        }
    }

    /// The rational quadratic that is a quarter circle: every point is on the unit circle, and
    /// the arc is pi/2 long.
    #[test]
    fn a_rational_quarter_circle_stays_on_the_circle_and_has_the_right_length() {
        let s = quarter_circle();
        let pts = spline_points(&s, 0.0).expect("points");
        assert!(pts.len() >= 6);
        for p in &pts {
            assert!(((p[0] * p[0] + p[1] * p[1]).sqrt() - 1.0).abs() < 1e-9, "{p:?}");
        }
        assert!((pts[0][0] - 1.0).abs() < 1e-12 && (pts[pts.len() - 1][1] - 1.0).abs() < 1e-12);
        let l = spline_length(&s).unwrap();
        assert!((l - std::f64::consts::FRAC_PI_2).abs() < 1e-5, "{l}");
    }

    /// Automatic mode keeps the polyline within the lisp's chord height of the curve.
    #[test]
    fn automatic_vertices_stay_within_the_chord_tolerance() {
        let pts = spline_points(&quarter_circle(), 0.0).unwrap();
        let tol = (1e-4f64).max(0.0008 * std::f64::consts::FRAC_PI_2);
        for k in 0..=200 {
            let th = std::f64::consts::FRAC_PI_2 * k as f64 / 200.0;
            let d = dist_to_polyline([th.cos(), th.sin(), 0.0], &pts);
            assert!(d <= tol * 1.05, "theta {th}: {d} > {tol}");
        }
    }

    /// Vertices 0.5 apart along a unit quarter circle are at angles 0, 0.5, 1.0, 1.5 radians,
    /// then the end of the arc (pi/2 is 0.07 beyond the last one).
    #[test]
    fn even_spacing_is_by_distance_along_the_curve() {
        let pts = spline_points(&quarter_circle(), 0.5).unwrap();
        assert_eq!(pts.len(), 5);
        for (p, th) in pts.iter().zip([0.0, 0.5, 1.0, 1.5]) {
            assert!((p[0] - f64::cos(th)).abs() < 1e-4 && (p[1] - f64::sin(th)).abs() < 1e-4, "{p:?} at {th}");
        }
        let end = pts[4];
        assert!((end[0]).abs() < 1e-9 && (end[1] - 1.0).abs() < 1e-9);
    }

    #[test]
    fn a_distance_that_divides_the_length_does_not_repeat_the_end() {
        let mut s = Spline::from_control_points(1, vec![v(0.0, 0.0, 0.0), v(10.0, 0.0, 0.0)]);
        s.knots = vec![0.0, 0.0, 1.0, 1.0];
        let pts = spline_points(&s, 2.5).unwrap();
        let xs: Vec<f64> = pts.iter().map(|p| p[0]).collect();
        assert_eq!(pts.len(), 5, "{xs:?}");
        for (x, e) in xs.iter().zip([0.0, 2.5, 5.0, 7.5, 10.0]) {
            assert!((x - e).abs() < 1e-6, "{xs:?}");
        }
    }

    /// A fit spline has no control points; the curve passes through every fit point.
    #[test]
    fn a_fit_spline_passes_through_its_fit_points() {
        let fit = [v(0.0, 0.0, 0.0), v(2.0, 3.0, 1.0), v(5.0, 3.0, 2.0), v(7.0, 0.0, 4.0), v(9.0, 1.0, 4.0)];
        let s = Spline::from_fit_points(fit.to_vec());
        assert!(s.control_points.is_empty());
        let len_total = spline_length(&s).unwrap();
        let tol = 0.0008 * len_total;
        // Automatic mode: the polyline hugs every fit point to within the chord tolerance.
        let auto = spline_points(&s, 0.0).expect("points");
        for f in &fit {
            let d = dist_to_polyline([f.x, f.y, f.z], &auto);
            assert!(d <= tol * 1.5 + 1e-9, "fit point {f:?} is {d} off (tol {tol})");
        }
        // Evenly spaced: the vertices are on the curve (the chords between them cut the bends,
        // so the fit points themselves can be further off), start at the first fit point, and
        // no gap is longer than the distance.
        let even = spline_points(&s, 0.5).expect("points");
        assert_eq!(even[0], [0.0, 0.0, 0.0]);
        for p in &even {
            let d = dist_to_polyline(*p, &auto);
            assert!(d <= tol * 1.5 + 1e-9, "vertex {p:?} is {d} off the curve");
        }
        // (Distances are measured along a fine polyline of the curve, good to about 0.02 %.)
        for w in even[..even.len() - 1].windows(2) {
            let d = len(sub(w[1], w[0]));
            assert!(d <= 0.5 * 1.001 && d > 0.4, "gap {d}");
        }
    }

    #[test]
    fn collinear_fit_points_give_two_vertices_in_automatic_mode() {
        let s = Spline::from_fit_points(vec![v(0.0, 0.0, 0.0), v(1.0, 1.0, 1.0), v(3.0, 3.0, 3.0), v(4.0, 4.0, 4.0)]);
        let pts = spline_points(&s, 0.0).unwrap();
        assert_eq!(pts.len(), 2, "{pts:?}");
        assert_eq!(pts[0], [0.0, 0.0, 0.0]);
        assert!((pts[1][0] - 4.0).abs() < 1e-9);
    }

    #[test]
    fn periodic_and_closed_splines_and_empty_ones_are_left_alone() {
        let mut s = Spline::from_fit_points(vec![v(0.0, 0.0, 0.0), v(1.0, 1.0, 0.0), v(2.0, 0.0, 0.0)]);
        s.flags.closed = true;
        assert!(spline_points(&s, 0.0).is_none());
        let mut p = Spline::from_fit_points(vec![v(0.0, 0.0, 0.0), v(1.0, 1.0, 0.0), v(2.0, 0.0, 0.0)]);
        p.flags.periodic = true;
        assert!(spline_points(&p, 1.0).is_none());
        assert!(spline_points(&Spline::new(), 0.0).is_none());
    }
}
