//! Writes tiles of shapes as a server sends them.

/// What a feature says under a key.
#[derive(Debug, Clone, PartialEq)]
pub enum Says {
    Text(&'static str),
    Number(f64),
    Flag(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Is {
    Point = 1,
    Line = 2,
    Area = 3,
}

pub type Feature = (Is, Vec<(&'static str, Says)>, Vec<Vec<[i32; 2]>>);

/// A tile of `layers`, each with how many units its side has.
pub fn tile(layers: &[(&str, u32, Vec<Feature>)]) -> Vec<u8> {
    let mut tile = Vec::new();
    for (name, extent, features) in layers {
        bytes(&mut tile, 3, &layer(name, *extent, features));
    }
    tile
}

fn layer(name: &str, extent: u32, features: &[Feature]) -> Vec<u8> {
    let mut layer = Vec::new();
    number(&mut layer, 15, 2);
    bytes(&mut layer, 1, name.as_bytes());
    let (mut keys, mut values) = (Vec::new(), Vec::new());
    for (is, says, parts) in features {
        let mut tags = Vec::new();
        for (key, value) in says {
            varint(&mut tags, place(&mut keys, key));
            varint(&mut tags, place(&mut values, value));
        }
        let mut feature = Vec::new();
        bytes(&mut feature, 2, &tags);
        number(&mut feature, 3, *is as u64);
        bytes(&mut feature, 4, &geometry(*is, parts));
        bytes(&mut layer, 2, &feature);
    }
    for key in keys {
        bytes(&mut layer, 3, key.as_bytes());
    }
    for value in values {
        let mut said = Vec::new();
        match value {
            Says::Text(text) => bytes(&mut said, 1, text.as_bytes()),
            Says::Number(number) => {
                varint(&mut said, 3 << 3 | 1);
                said.extend(number.to_le_bytes());
            }
            Says::Flag(flag) => number(&mut said, 7, u64::from(*flag)),
        }
        bytes(&mut layer, 4, &said);
    }
    number(&mut layer, 5, u64::from(extent));
    layer
}

fn place<'a, T: PartialEq>(list: &mut Vec<&'a T>, item: &'a T) -> u64 {
    let at = list.iter().position(|own| *own == item);
    at.unwrap_or_else(|| {
        list.push(item);
        list.len() - 1
    }) as u64
}

pub fn geometry(is: Is, parts: &[Vec<[i32; 2]>]) -> Vec<u8> {
    let mut geometry = Vec::new();
    let mut at = [0, 0];
    for part in parts {
        for (index, count) in [(0, 1), (1, part.len() as u64 - 1)] {
            if count == 0 {
                continue;
            }
            varint(&mut geometry, count << 3 | (index as u64 + 1));
            for point in part.iter().skip(index).take(count as usize) {
                for axis in 0..2 {
                    let step = i64::from(point[axis] - at[axis]);
                    varint(&mut geometry, ((step << 1) ^ (step >> 63)).cast_unsigned());
                }
                at = *point;
            }
        }
        if is == Is::Area {
            varint(&mut geometry, 1 << 3 | 7);
        }
    }
    geometry
}

pub fn varint(out: &mut Vec<u8>, mut number: u64) {
    while number >= 0x80 {
        out.push(number as u8 | 0x80);
        number >>= 7;
    }
    out.push(number as u8);
}

pub fn number(out: &mut Vec<u8>, field: u64, number: u64) {
    varint(out, field << 3);
    varint(out, number);
}

pub fn bytes(out: &mut Vec<u8>, field: u64, bytes: &[u8]) {
    varint(out, field << 3 | 2);
    varint(out, bytes.len() as u64);
    out.extend(bytes);
}
