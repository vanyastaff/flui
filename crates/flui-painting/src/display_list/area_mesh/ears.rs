//! Cuts an area into triangles by its ears: a corner whose triangle holds no other corner is taken
//! off, again and again. The way of `mapbox/earcut` (ISC licence), which takes areas as maps have
//! them: rings that touch, cross or run back over themselves give triangles that are wrong where the
//! ring is and nowhere else.
//!
//! Corners stand in a ring of links, and a long ring is looked through in the order of a curve that
//! fills the plane, so that a corner is held against those near it. A comb of long teeth still takes
//! a time that grows with the square of its corners, so every step is counted.

/// More steps than an area may take were taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TooManySteps;

/// The rings longer than this are looked through by the curve.
const LONG: usize = 80;

/// What of the curve a side of the area is long.
const CURVE_SIDE: f64 = 32767.0;

type Link = u32;

#[derive(Clone, Copy, Debug)]
struct Corner {
    /// Which of the caller's points it is. Two corners may be one point.
    point: u32,
    x: f64,
    y: f64,
    before: Link,
    after: Link,
    /// Its place on the curve, and the corners beside it there.
    curve: u32,
    lower: Link,
    higher: Link,
}

const NOBODY: Link = Link::MAX;

/// What is still to be cut: a ring, and what was tried on it.
struct Rest {
    ear: Link,
    tried: EarClipOutcome,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EarClipOutcome {
    Nothing,
    /// Its flat corners are gone.
    Flat,
    /// So are the places where it crosses itself.
    Crossings,
}

/// The corners of one area. Its room is used again by the next.
#[derive(Debug, Default)]
pub(super) struct Ears {
    corners: Vec<Corner>,
    order: Vec<Link>,
    /// The first point of each hole that lies outside, and so cuts nothing.
    outside: Vec<u32>,
}

/// Counts the steps down.
struct Steps<'a>(&'a mut u32);

impl Steps<'_> {
    fn take(&mut self) -> Result<(), TooManySteps> {
        *self.0 = self.0.checked_sub(1).ok_or(TooManySteps)?;
        Ok(())
    }
}

/// How the points of the area are placed on the curve: its corner, and what a unit is there.
#[derive(Clone, Copy)]
struct Curve {
    left: f64,
    top: f64,
    unit: f64,
}

impl Curve {
    fn at(self, x: f64, y: f64) -> u32 {
        let spread = |at: f64| {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "from 0 to `CURVE_SIDE`"
            )]
            let mut bits = at as u32;
            bits = (bits | (bits << 8)) & 0x00FF_00FF;
            bits = (bits | (bits << 4)) & 0x0F0F_0F0F;
            bits = (bits | (bits << 2)) & 0x3333_3333;
            (bits | (bits << 1)) & 0x5555_5555
        };
        spread((x - self.left) * self.unit) | (spread((y - self.top) * self.unit) << 1)
    }
}

impl Ears {
    /// Adds to `triangles` those of the area inside `rings`, the first of which is its outer one and
    /// the others the holes in it, three points each. A ring is the numbers its points have in
    /// `triangles`, one after another from its `u32`, and the points, three or more of them.
    ///
    /// # Errors
    ///
    /// `steps` ran out; `triangles` holds some of the area then.
    pub(super) fn cut<'a>(
        &mut self,
        rings: impl Iterator<Item = (u32, &'a [[f32; 2]])>,
        steps: &mut u32,
        triangles: &mut Vec<u32>,
    ) -> Result<(), TooManySteps> {
        self.corners.clear();
        self.outside.clear();
        let mut steps = Steps(steps);
        let mut outer = None;
        let mut holes = Vec::new();
        for (first, points) in rings {
            let is_outer = outer.is_none();
            let ring = self.link(first, points, is_outer);
            if is_outer {
                outer = Some(ring);
            } else {
                holes.push((self.leftmost(ring), first));
            }
        }
        let Some(mut outer) = outer else {
            return Ok(());
        };
        if !holes.is_empty() {
            outer = self.join(holes, outer, &mut steps)?;
        }
        // Corners along a straight side are no ears, and would be passed again and again.
        let outer = self.drop_flat(outer, outer, &mut steps)?;
        let curve = self.curve();
        let mut rests = vec![Rest {
            ear: outer,
            tried: EarClipOutcome::Nothing,
        }];
        while let Some(rest) = rests.pop() {
            self.cut_ears(rest, curve, &mut steps, &mut rests, triangles)?;
        }
        Ok(())
    }

    /// Whether the last area had the hole whose points begin with the number `first` outside of it.
    pub(super) fn is_outside(&self, first: u32) -> bool {
        self.outside.contains(&first)
    }

    fn curve(&self) -> Option<Curve> {
        if self.corners.len() <= LONG {
            return None;
        }
        let (mut left, mut top) = (f64::INFINITY, f64::INFINITY);
        let (mut right, mut bottom) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
        for corner in &self.corners {
            (left, top) = (left.min(corner.x), top.min(corner.y));
            (right, bottom) = (right.max(corner.x), bottom.max(corner.y));
        }
        let side = (right - left).max(bottom - top);
        (side > 0.0).then_some(Curve {
            left,
            top,
            unit: CURVE_SIDE / side,
        })
    }

    /// Links the corners of a ring, clockwise where `clockwise`, and answers one of them.
    fn link(&mut self, first: u32, points: &[[f32; 2]], clockwise: bool) -> Link {
        let start = self.corners.len() as Link;
        let count = points.len() as Link;
        let is_clockwise = twice_the_area(points) > 0.0;
        let forward = is_clockwise == clockwise;
        self.corners
            .extend((0..count).zip(points).map(|(at, &[x, y])| {
                let (back, on) = (start + (at + count - 1) % count, start + (at + 1) % count);
                let (before, after) = if forward { (back, on) } else { (on, back) };
                Corner {
                    point: first + at,
                    x: f64::from(x),
                    y: f64::from(y),
                    before,
                    after,
                    curve: 0,
                    lower: NOBODY,
                    higher: NOBODY,
                }
            }));
        start
    }

    fn of(&self, link: Link) -> &Corner {
        &self.corners[link as usize]
    }

    fn before(&self, link: Link) -> Link {
        self.of(link).before
    }

    fn after(&self, link: Link) -> Link {
        self.of(link).after
    }

    fn leftmost(&self, ring: Link) -> Link {
        let (mut at, mut found) = (ring, ring);
        loop {
            let (it, best) = (self.of(at), self.of(found));
            if (it.x, it.y) < (best.x, best.y) {
                found = at;
            }
            at = it.after;
            if at == ring {
                return found;
            }
        }
    }

    /// Twice the area of the triangle, above zero where its corners go against the clock.
    fn turn(&self, a: Link, b: Link, c: Link) -> f64 {
        let (a, b, c) = (self.of(a), self.of(b), self.of(c));
        (b.y - a.y) * (c.x - b.x) - (b.x - a.x) * (c.y - b.y)
    }

    fn is_one_place(&self, a: Link, b: Link) -> bool {
        let (a, b) = (self.of(a), self.of(b));
        a.x == b.x && a.y == b.y
    }

    fn remove(&mut self, link: Link) {
        let Corner {
            before,
            after,
            lower,
            higher,
            ..
        } = *self.of(link);
        self.corners[after as usize].before = before;
        self.corners[before as usize].after = after;
        if lower != NOBODY {
            self.corners[lower as usize].higher = higher;
        }
        if higher != NOBODY {
            self.corners[higher as usize].lower = lower;
        }
    }

    /// Takes the corners off that are flat or stand on the one after them, from `start` round to
    /// `end`, and answers one that stays.
    fn drop_flat(
        &mut self,
        start: Link,
        end: Link,
        steps: &mut Steps<'_>,
    ) -> Result<Link, TooManySteps> {
        let (mut at, mut end) = (start, end);
        loop {
            steps.take()?;
            let (before, after) = (self.before(at), self.after(at));
            if self.is_one_place(at, after) || self.turn(before, at, after) == 0.0 {
                self.remove(at);
                (at, end) = (before, before);
                if at == self.after(at) {
                    return Ok(end);
                }
                continue;
            }
            at = after;
            if at == end {
                return Ok(end);
            }
        }
    }

    /// Cuts the ears of a ring; what is left of it once there is none more goes to `rests`.
    fn cut_ears(
        &mut self,
        Rest { mut ear, tried }: Rest,
        curve: Option<Curve>,
        steps: &mut Steps<'_>,
        rests: &mut Vec<Rest>,
        triangles: &mut Vec<u32>,
    ) -> Result<(), TooManySteps> {
        if tried == EarClipOutcome::Nothing
            && let Some(curve) = curve
        {
            self.sort_along(curve, ear);
        }
        let mut stop = ear;
        while self.before(ear) != self.after(ear) {
            // A corner that is no ear at a glance costs a glance: a coast has thousands to pass.
            steps.take()?;
            let (before, after) = (self.before(ear), self.after(ear));
            let is_ear = match curve {
                Some(curve) => self.is_ear_by(curve, ear, steps)?,
                None => self.is_ear(ear, steps)?,
            };
            if is_ear {
                triangles.extend([before, ear, after].map(|link| self.of(link).point));
                self.remove(ear);
                // The one after the next makes for fewer slivers.
                ear = self.after(after);
                stop = ear;
                continue;
            }
            ear = after;
            if ear != stop {
                continue;
            }
            match tried {
                EarClipOutcome::Nothing => {
                    let ear = self.drop_flat(ear, ear, steps)?;
                    let tried = EarClipOutcome::Flat;
                    rests.push(Rest { ear, tried });
                }
                EarClipOutcome::Flat => {
                    let ear = self.drop_flat(ear, ear, steps)?;
                    let ear = self.uncross(ear, steps, triangles)?;
                    let tried = EarClipOutcome::Crossings;
                    rests.push(Rest { ear, tried });
                }
                EarClipOutcome::Crossings => self.split(ear, steps, rests)?,
            }
            return Ok(());
        }
        Ok(())
    }

    /// Whether no corner of the ring stands in the triangle of `ear`.
    fn is_ear(&self, ear: Link, steps: &mut Steps<'_>) -> Result<bool, TooManySteps> {
        let (a, c) = (self.before(ear), self.after(ear));
        if self.turn(a, ear, c) >= 0.0 {
            return Ok(false);
        }
        let triangle = Triangle::of([self.of(a), self.of(ear), self.of(c)]);
        let mut at = self.after(c);
        while at != a {
            steps.take()?;
            if triangle.is_spoiled_by(self, at) {
                return Ok(false);
            }
            at = self.after(at);
        }
        Ok(true)
    }

    /// [`Self::is_ear`], asking those alone that stand near the triangle on the curve.
    fn is_ear_by(
        &self,
        curve: Curve,
        ear: Link,
        steps: &mut Steps<'_>,
    ) -> Result<bool, TooManySteps> {
        let (a, c) = (self.before(ear), self.after(ear));
        if self.turn(a, ear, c) >= 0.0 {
            return Ok(false);
        }
        let triangle = Triangle::of([self.of(a), self.of(ear), self.of(c)]);
        let [left, top, right, bottom] = triangle.around;
        let (least, most) = (curve.at(left, top), curve.at(right, bottom));
        let (mut lower, mut higher) = (self.of(ear).lower, self.of(ear).higher);
        let is_in = |at: Link| (least..=most).contains(&self.of(at).curve);
        loop {
            let (goes_down, goes_up) = (
                lower != NOBODY && is_in(lower),
                higher != NOBODY && is_in(higher),
            );
            if !goes_down && !goes_up {
                return Ok(true);
            }
            steps.take()?;
            for (goes, at) in [(goes_down, lower), (goes_up, higher)] {
                if goes && at != a && at != c && triangle.is_spoiled_by(self, at) {
                    return Ok(false);
                }
            }
            if goes_down {
                lower = self.of(lower).lower;
            }
            if goes_up {
                higher = self.of(higher).higher;
            }
        }
    }

    fn sort_along(&mut self, curve: Curve, start: Link) {
        let mut order = std::mem::take(&mut self.order);
        order.clear();
        let mut at = start;
        loop {
            let corner = &mut self.corners[at as usize];
            corner.curve = curve.at(corner.x, corner.y);
            order.push(at);
            at = corner.after;
            if at == start {
                break;
            }
        }
        order.sort_unstable_by_key(|&link| (self.of(link).curve, link));
        for (at, &link) in order.iter().enumerate() {
            let beside =
                |at: Option<usize>| at.and_then(|at| order.get(at)).copied().unwrap_or(NOBODY);
            let corner = &mut self.corners[link as usize];
            corner.lower = beside(at.checked_sub(1));
            corner.higher = beside(at.checked_add(1));
        }
        self.order = order;
    }

    /// Cuts off the small loops where a segment crosses the one after the next.
    fn uncross(
        &mut self,
        start: Link,
        steps: &mut Steps<'_>,
        triangles: &mut Vec<u32>,
    ) -> Result<Link, TooManySteps> {
        let (mut start, mut at) = (start, start);
        loop {
            steps.take()?;
            let (a, next) = (self.before(at), self.after(at));
            let b = self.after(next);
            if !self.is_one_place(a, b)
                && self.do_cross([a, at], [next, b])
                && self.is_locally_inside(a, b)
                && self.is_locally_inside(b, a)
            {
                triangles.extend([a, at, b].map(|link| self.of(link).point));
                self.remove(at);
                self.remove(next);
                (at, start) = (b, b);
            }
            at = self.after(at);
            if at == start {
                return self.drop_flat(at, at, steps);
            }
        }
    }

    /// Splits the ring in two by a line between two of its corners that lies in it, for each to be
    /// cut by itself.
    fn split(
        &mut self,
        start: Link,
        steps: &mut Steps<'_>,
        rests: &mut Vec<Rest>,
    ) -> Result<(), TooManySteps> {
        let mut a = start;
        loop {
            let mut b = self.after(self.after(a));
            while b != self.before(a) {
                steps.take()?;
                if self.of(a).point != self.of(b).point && self.is_diagonal(a, b, steps)? {
                    let c = self.bridge(a, b);
                    for half in [c, a] {
                        let ear = self.drop_flat(half, self.after(half), steps)?;
                        let tried = EarClipOutcome::Nothing;
                        rests.push(Rest { ear, tried });
                    }
                    return Ok(());
                }
                b = self.after(b);
            }
            a = self.after(a);
            if a == start {
                return Ok(());
            }
        }
    }

    /// Joins the holes to the outer ring, from the left to the right.
    fn join(
        &mut self,
        mut holes: Vec<(Link, u32)>,
        mut outer: Link,
        steps: &mut Steps<'_>,
    ) -> Result<Link, TooManySteps> {
        let steepness = |link: Link| {
            let (at, after) = (self.of(link), self.of(self.after(link)));
            (after.y - at.y) / (after.x - at.x)
        };
        holes.sort_unstable_by(|&(a, _), &(b, _)| {
            let (left, right) = (self.of(a), self.of(b));
            (left.x.total_cmp(&right.x))
                .then(left.y.total_cmp(&right.y))
                // Of two that start at one place the one below lies nearer.
                .then_with(|| steepness(a).total_cmp(&steepness(b)))
                .then(a.cmp(&b))
        });
        for (hole, first) in holes {
            let Some(bridge) = self.bridge_to(hole, outer, steps)? else {
                self.outside.push(first);
                continue;
            };
            let back = self.bridge(bridge, hole);
            self.drop_flat(back, self.after(back), steps)?;
            outer = self.drop_flat(bridge, self.after(bridge), steps)?;
        }
        Ok(outer)
    }

    /// The corner of the outer ring that sees the leftmost one of `hole`.
    fn bridge_to(
        &self,
        hole: Link,
        outer: Link,
        steps: &mut Steps<'_>,
    ) -> Result<Option<Link>, TooManySteps> {
        let (hole_x, hole_y) = (self.of(hole).x, self.of(hole).y);
        if self.is_one_place(hole, outer) {
            return Ok(Some(outer));
        }
        // The segment nearest to the left.
        let mut nearest = f64::NEG_INFINITY;
        let mut found = None;
        let mut at = outer;
        loop {
            steps.take()?;
            let after = self.after(at);
            if self.is_one_place(hole, after) {
                return Ok(Some(after));
            }
            let (from, to) = (self.of(at), self.of(after));
            if hole_y <= from.y && hole_y >= to.y && from.y != to.y {
                let x = from.x + (hole_y - from.y) * (to.x - from.x) / (to.y - from.y);
                if x <= hole_x && x > nearest {
                    nearest = x;
                    let end = if from.x < to.x { at } else { after };
                    found = Some(end);
                    if x == hole_x {
                        return Ok(found);
                    }
                }
            }
            at = after;
            if at == outer {
                break;
            }
        }
        let Some(mut bridge) = found else {
            return Ok(None);
        };
        // A corner between that segment and the hole hides its end; of those the one seen under the
        // least angle hides nothing.
        let stop = bridge;
        at = stop;
        let (end_x, end_y) = (self.of(bridge).x, self.of(bridge).y);
        let (above, below) = if hole_y < end_y {
            (hole_x, nearest)
        } else {
            (nearest, hole_x)
        };
        let hides = Triangle::new([[above, hole_y], [end_x, end_y], [below, hole_y]]);
        let mut least = f64::INFINITY;
        loop {
            steps.take()?;
            let it = self.of(at);
            if hole_x >= it.x && it.x >= end_x && hole_x != it.x && hides.holds(it.x, it.y) {
                let angle = (hole_y - it.y).abs() / (hole_x - it.x);
                let best = self.of(bridge);
                let wins = angle < least
                    || (angle == least
                        && (it.x > best.x
                            || (it.x == best.x && self.is_sector_within(bridge, at))));
                if wins && self.is_locally_inside(at, hole) {
                    (bridge, least) = (at, angle);
                }
            }
            at = it.after;
            if at == stop {
                return Ok(Some(bridge));
            }
        }
    }

    /// Whether the angle at `inner` lies within the one at `outer`, which stands at the same place.
    fn is_sector_within(&self, outer: Link, inner: Link) -> bool {
        self.turn(self.before(outer), outer, self.before(inner)) < 0.0
            && self.turn(self.after(inner), outer, self.after(outer)) < 0.0
    }

    /// Links `a` with `b` there and back. One ring becomes two, or two become one; the answer is the
    /// other `b`.
    fn bridge(&mut self, a: Link, b: Link) -> Link {
        let other_a = self.corners.len() as Link;
        let other_b = other_a + 1;
        let (after_a, before_b) = (self.after(a), self.before(b));
        let copy = |link: Link, before, after| Corner {
            before,
            after,
            curve: 0,
            lower: NOBODY,
            higher: NOBODY,
            ..*self.of(link)
        };
        let copies = [copy(a, other_b, after_a), copy(b, before_b, other_a)];
        self.corners.extend(copies);
        self.corners[a as usize].after = b;
        self.corners[b as usize].before = a;
        self.corners[after_a as usize].before = other_a;
        self.corners[before_b as usize].after = other_b;
        other_b
    }

    fn is_diagonal(&self, a: Link, b: Link, steps: &mut Steps<'_>) -> Result<bool, TooManySteps> {
        let point = |link: Link| self.of(link).point;
        if point(self.after(a)) == point(b) || point(self.before(a)) == point(b) {
            return Ok(false);
        }
        let turns = |link: Link| self.turn(self.before(link), link, self.after(link)) > 0.0;
        if self.is_one_place(a, b) && turns(a) && turns(b) {
            return Ok(!self.crosses_ring(a, b, steps)?);
        }
        if !(self.is_locally_inside(a, b) && self.is_locally_inside(b, a)) {
            return Ok(false);
        }
        // Neither half is flat.
        let has_area = self.turn(self.before(a), a, self.before(b)) != 0.0
            || self.turn(a, self.before(b), b) != 0.0;
        Ok(has_area && !self.crosses_ring(a, b, steps)? && self.is_middle_inside(a, b, steps)?)
    }

    fn crosses_ring(&self, a: Link, b: Link, steps: &mut Steps<'_>) -> Result<bool, TooManySteps> {
        let ends = [self.of(a).point, self.of(b).point];
        let mut at = a;
        loop {
            steps.take()?;
            let after = self.after(at);
            let touches = [at, after]
                .iter()
                .any(|&link| ends.contains(&self.of(link).point));
            if !touches && self.do_cross([at, after], [a, b]) {
                return Ok(true);
            }
            at = after;
            if at == a {
                return Ok(false);
            }
        }
    }

    fn do_cross(&self, [a, b]: [Link; 2], [c, d]: [Link; 2]) -> bool {
        let sign = |turn: f64| (turn > 0.0) as i8 - (turn < 0.0) as i8;
        let (of_c, of_d) = (sign(self.turn(a, b, c)), sign(self.turn(a, b, d)));
        let (of_a, of_b) = (sign(self.turn(c, d, a)), sign(self.turn(c, d, b)));
        if of_c != of_d && of_a != of_b {
            return true;
        }
        // Three on one line.
        let is_on = |a: Link, at: Link, b: Link| {
            let (a, at, b) = (self.of(a), self.of(at), self.of(b));
            at.x <= a.x.max(b.x)
                && at.x >= a.x.min(b.x)
                && at.y <= a.y.max(b.y)
                && at.y >= a.y.min(b.y)
        };
        (of_c == 0 && is_on(a, c, b))
            || (of_d == 0 && is_on(a, d, b))
            || (of_a == 0 && is_on(c, a, d))
            || (of_b == 0 && is_on(c, b, d))
    }

    /// Whether the way from `a` to `b` begins inside the ring.
    fn is_locally_inside(&self, a: Link, b: Link) -> bool {
        let (before, after) = (self.before(a), self.after(a));
        if self.turn(before, a, after) < 0.0 {
            self.turn(a, b, after) >= 0.0 && self.turn(a, before, b) >= 0.0
        } else {
            self.turn(a, b, before) < 0.0 || self.turn(a, after, b) < 0.0
        }
    }

    fn is_middle_inside(
        &self,
        a: Link,
        b: Link,
        steps: &mut Steps<'_>,
    ) -> Result<bool, TooManySteps> {
        let (x, y) = (
            f64::midpoint(self.of(a).x, self.of(b).x),
            f64::midpoint(self.of(a).y, self.of(b).y),
        );
        let mut inside = false;
        let mut at = a;
        loop {
            steps.take()?;
            let from = self.of(at);
            let to = self.of(from.after);
            if (from.y > y) != (to.y > y)
                && x < (to.x - from.x) * (y - from.y) / (to.y - from.y) + from.x
            {
                inside = !inside;
            }
            at = from.after;
            if at == a {
                return Ok(inside);
            }
        }
    }
}

/// Twice the area inside `ring`, above zero where it goes clockwise on a screen, whose `y` grows
/// downwards.
pub(super) fn twice_the_area(ring: &[[f32; 2]]) -> f64 {
    let Some(&[from_x, from_y]) = ring.first() else {
        return 0.0;
    };
    // Counted from a point of the ring, so that a small one far away keeps its digits.
    let from = |[x, y]: [f32; 2]| {
        (
            f64::from(x) - f64::from(from_x),
            f64::from(y) - f64::from(from_y),
        )
    };
    let ends = ring.iter().zip(ring.iter().cycle().skip(1));
    ends.map(|(&a, &b)| {
        let ((ax, ay), (bx, by)) = (from(a), from(b));
        ax * by - bx * ay
    })
    .sum()
}

/// A triangle that is asked what stands in it.
struct Triangle {
    corners: [[f64; 2]; 3],
    /// Left, top, right and bottom.
    around: [f64; 4],
}

impl Triangle {
    fn of(corners: [&Corner; 3]) -> Self {
        Self::new(corners.map(|corner| [corner.x, corner.y]))
    }

    fn new(corners: [[f64; 2]; 3]) -> Self {
        let [[ax, ay], [bx, by], [cx, cy]] = corners;
        Self {
            corners,
            around: [
                ax.min(bx).min(cx),
                ay.min(by).min(cy),
                ax.max(bx).max(cx),
                ay.max(by).max(cy),
            ],
        }
    }

    fn holds(&self, x: f64, y: f64) -> bool {
        let [[ax, ay], [bx, by], [cx, cy]] = self.corners;
        (cx - x) * (ay - y) >= (ax - x) * (cy - y)
            && (ax - x) * (by - y) >= (bx - x) * (ay - y)
            && (bx - x) * (cy - y) >= (cx - x) * (by - y)
    }

    /// Whether the corner `at`, which is none of the triangle's, stands in it and keeps it from being
    /// an ear.
    fn is_spoiled_by(&self, ears: &Ears, at: Link) -> bool {
        let &Corner {
            x,
            y,
            before,
            after,
            ..
        } = ears.of(at);
        let [left, top, right, bottom] = self.around;
        x >= left
            && x <= right
            && y >= top
            && y <= bottom
            && [x, y] != self.corners[0]
            && self.holds(x, y)
            && ears.turn(before, at, after) >= 0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each corner that is passed is a step, or a long coast would hold the thread for seconds with
    /// few of them taken.
    ///
    /// Red-check: only the looks into triangles are counted.
    /// ```diff
    /// src/display_list/area_mesh/ears.rs
    ///              // A corner that is no ear at a glance costs a glance: a coast has thousands to pass.
    /// -            steps.take()?;
    /// ```
    #[test]
    fn a_corner_passed_at_a_glance_is_a_step() {
        // Every second corner of either side is bent inwards, and is no ear.
        let long = 1024_u16;
        let bend = |at: u16| if at.is_multiple_of(2) { 0.0 } else { 0.001 };
        let along = (0..long).map(|at| [f32::from(at), bend(at)]);
        let back = (0..long).rev().map(|at| [f32::from(at), 1.0 - bend(at)]);
        let ring: Vec<_> = along.chain(back).collect();
        let given = 1 << 21;
        let mut left = given;
        let mut triangles = Vec::new();
        let done = Ears::default().cut([(0, &ring[..])].into_iter(), &mut left, &mut triangles);
        assert_eq!(done, Ok(()));
        assert_eq!(triangles.len(), 3 * (ring.len() - 2));
        // It is 400 000, a third of which are looks into triangles.
        assert!(given - left > 300_000, "{} steps", given - left);
    }
}
