use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct H264ParameterSets {
    units: BTreeMap<(u8, u8), Vec<u8>>,
    color: Option<H264ColorSignal>,
}

/// Matrix coefficients signaled in the SPS VUI (ITU-T H.264 Table E-5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum H264ColorMatrix {
    Bt601,
    Bt709,
    Bt2020,
}

/// Sample range and matrix of the decoded YUV, from the latest SPS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct H264ColorSignal {
    pub full_range: bool,
    /// `None` when the stream does not signal a usable matrix.
    pub matrix: Option<H264ColorMatrix>,
}

impl Default for H264ColorSignal {
    /// H.264 defaults `video_full_range_flag` to 0 when VUI omits it.
    fn default() -> Self {
        Self {
            full_range: false,
            matrix: None,
        }
    }
}

impl H264ParameterSets {
    pub fn retain(&mut self, access_unit: &[u8]) -> Result<(), String> {
        let mut updates = BTreeMap::new();
        for unit in openh264::nal_units(access_unit) {
            let Some(&header) = unit.get(3) else {
                continue;
            };
            let kind = header & 0x1f;
            if !matches!(kind, 7 | 8) {
                continue;
            }
            if unit.len() > 64 * 1024 {
                return Err("H.264 parameter set exceeds 64 KiB".to_owned());
            }
            let id = parameter_set_id(kind, &unit[4..])
                .ok_or_else(|| "invalid H.264 parameter-set identifier".to_owned())?;
            updates.insert((kind, id), unit);
        }
        for (key, unit) in updates {
            if key.0 == 7 {
                self.color = Some(sps_color_signal(&unit[4..]).unwrap_or_default());
            }
            if self.units.get(&key).is_none_or(|cached| cached != unit) {
                self.units.insert(key, unit.to_vec());
            }
        }
        Ok(())
    }

    pub fn replay(&self) -> Vec<u8> {
        self.units.values().flatten().copied().collect()
    }

    /// Color signaling of the most recent SPS, or the H.264 default before one arrives.
    pub fn color_signal(&self) -> H264ColorSignal {
        self.color.unwrap_or_default()
    }
}

fn rbsp(bytes: &[u8]) -> impl Iterator<Item = u8> + '_ {
    let mut zeroes = 0;
    bytes.iter().copied().filter(move |&byte| {
        if zeroes == 2 && byte == 3 {
            zeroes = 0;
            return false;
        }
        zeroes = if byte == 0 { (zeroes + 1).min(2) } else { 0 };
        true
    })
}

struct BitReader<I> {
    bits: I,
}

impl<I: Iterator<Item = u8>> BitReader<I> {
    fn bit(&mut self) -> Option<u32> {
        self.bits.next().map(u32::from)
    }

    fn bits(&mut self, count: u32) -> Option<u32> {
        let mut value = 0;
        for _ in 0..count {
            value = (value << 1) | self.bit()?;
        }
        Some(value)
    }

    fn ue(&mut self) -> Option<u32> {
        let mut leading_zeroes = 0;
        while self.bit()? == 0 {
            leading_zeroes += 1;
            if leading_zeroes > 31 {
                return None;
            }
        }
        Some((1_u32 << leading_zeroes) - 1 + self.bits(leading_zeroes)?)
    }

    fn se(&mut self) -> Option<i32> {
        let code = self.ue()?;
        let magnitude = code.div_ceil(2) as i32;
        Some(if code % 2 == 1 { magnitude } else { -magnitude })
    }

    fn skip_scaling_list(&mut self, size: usize) -> Option<()> {
        let mut last_scale = 8;
        let mut next_scale = 8;
        for _ in 0..size {
            if next_scale != 0 {
                next_scale = (last_scale + self.se()? + 256) % 256;
            }
            if next_scale != 0 {
                last_scale = next_scale;
            }
        }
        Some(())
    }
}

/// Reads `video_full_range_flag` and `matrix_coefficients` from an SPS payload
/// (the bytes after the NAL header). Returns `None` when the SPS is truncated.
fn sps_color_signal(bytes: &[u8]) -> Option<H264ColorSignal> {
    let mut reader = BitReader {
        bits: rbsp(bytes).flat_map(|byte| (0..8).rev().map(move |shift| (byte >> shift) & 1)),
    };
    let profile_idc = reader.bits(8)?;
    reader.bits(16)?; // constraint flags, level_idc
    reader.ue()?; // seq_parameter_set_id
    if matches!(
        profile_idc,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    ) {
        let chroma_format_idc = reader.ue()?;
        if chroma_format_idc == 3 {
            reader.bit()?; // separate_colour_plane_flag
        }
        reader.ue()?; // bit_depth_luma_minus8
        reader.ue()?; // bit_depth_chroma_minus8
        reader.bit()?; // qpprime_y_zero_transform_bypass_flag
        if reader.bit()? == 1 {
            let lists = if chroma_format_idc == 3 { 12 } else { 8 };
            for index in 0..lists {
                if reader.bit()? == 1 {
                    reader.skip_scaling_list(if index < 6 { 16 } else { 64 })?;
                }
            }
        }
    }
    reader.ue()?; // log2_max_frame_num_minus4
    match reader.ue()? {
        0 => {
            reader.ue()?; // log2_max_pic_order_cnt_lsb_minus4
        }
        1 => {
            reader.bit()?; // delta_pic_order_always_zero_flag
            reader.se()?; // offset_for_non_ref_pic
            reader.se()?; // offset_for_top_to_bottom_field
            for _ in 0..reader.ue()?.min(255) {
                reader.se()?;
            }
        }
        _ => {}
    }
    reader.ue()?; // max_num_ref_frames
    reader.bit()?; // gaps_in_frame_num_value_allowed_flag
    reader.ue()?; // pic_width_in_mbs_minus1
    reader.ue()?; // pic_height_in_map_units_minus1
    if reader.bit()? == 0 {
        reader.bit()?; // mb_adaptive_frame_field_flag
    }
    reader.bit()?; // direct_8x8_inference_flag
    if reader.bit()? == 1 {
        for _ in 0..4 {
            reader.ue()?; // frame_crop_*_offset
        }
    }
    let mut signal = H264ColorSignal::default();
    if reader.bit()? == 0 {
        return Some(signal); // no VUI
    }
    if reader.bit()? == 1 && reader.bits(8)? == 255 {
        reader.bits(32)?; // sar_width, sar_height
    }
    if reader.bit()? == 1 {
        reader.bit()?; // overscan_appropriate_flag
    }
    if reader.bit()? == 1 {
        reader.bits(3)?; // video_format
        signal.full_range = reader.bit()? == 1;
        if reader.bit()? == 1 {
            reader.bits(16)?; // colour_primaries, transfer_characteristics
            signal.matrix = match reader.bits(8)? {
                1 => Some(H264ColorMatrix::Bt709),
                5 | 6 => Some(H264ColorMatrix::Bt601),
                9 | 10 => Some(H264ColorMatrix::Bt2020),
                _ => None,
            };
        }
    }
    Some(signal)
}

fn parameter_set_id(kind: u8, bytes: &[u8]) -> Option<u8> {
    let mut bits = rbsp(bytes)
        .flat_map(|byte| (0..8).rev().map(move |shift| (byte >> shift) & 1))
        .skip(if kind == 7 { 24 } else { 0 });
    let mut leading_zeroes = 0;
    while bits.next()? == 0 {
        leading_zeroes += 1;
        if leading_zeroes > 8 {
            return None;
        }
    }
    let mut value = 1_u16;
    for _ in 0..leading_zeroes {
        value = (value << 1) | u16::from(bits.next()?);
    }
    let id = u8::try_from(value - 1).ok()?;
    (kind != 7 || id < 32).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parameter_sets_replace_only_matching_ids_and_replay_sequence_sets_first() {
        let mut sets = H264ParameterSets::default();
        sets.retain(&[0, 0, 1, 0x68, 0x80]).unwrap();
        sets.retain(&[0, 0, 1, 0x67, 66, 0, 30, 0x80]).unwrap();
        sets.retain(&[0, 0, 1, 0x68, 0x40]).unwrap();
        sets.retain(&[0, 0, 1, 0x68, 0xa0]).unwrap();
        assert_eq!(sets.units.len(), 3);
        assert_eq!(
            sets.replay(),
            [
                0, 0, 1, 0x67, 66, 0, 30, 0x80, 0, 0, 1, 0x68, 0xa0, 0, 0, 1, 0x68, 0x40
            ]
        );
    }

    #[test]
    fn invalid_parameter_set_does_not_replace_cached_configuration() {
        let mut sets = H264ParameterSets::default();
        sets.retain(&[0, 0, 1, 0x68, 0x80]).unwrap();
        let before = sets.replay();
        assert!(sets.retain(&[0, 0, 1, 0x68, 0xa0, 0, 0, 1, 0x67]).is_err());
        assert_eq!(sets.replay(), before);
        assert!(sets.retain(&[0, 0, 1, 0x68, 0, 0, 0]).is_err());
        assert_eq!(sets.replay(), before);
    }

    #[test]
    fn parameter_set_ids_are_bounded_and_skip_emulation_prevention() {
        assert_eq!(parameter_set_id(7, &[66, 0, 30, 0x80]), Some(0));
        assert_eq!(parameter_set_id(7, &[0, 0, 3, 0, 0x80]), Some(0));
        assert_eq!(parameter_set_id(7, &[66, 0, 30, 0x04, 0x00]), Some(31));
        assert_eq!(parameter_set_id(7, &[66, 0, 30, 0x04, 0x20]), None);
        assert_eq!(parameter_set_id(8, &[0, 0x80, 0]), Some(255));
        assert_eq!(parameter_set_id(8, &[0, 0x80, 0x80]), None);
    }

    #[test]
    fn oversized_parameter_set_does_not_change_the_cache() {
        let mut sets = H264ParameterSets::default();
        sets.retain(&[0, 0, 1, 0x68, 0x80]).unwrap();
        let before = sets.replay();
        let mut oversized = vec![0xff; 64 * 1024 + 1];
        oversized[..5].copy_from_slice(&[0, 0, 1, 0x68, 0x80]);
        assert!(sets.retain(&oversized).is_err());
        assert_eq!(sets.replay(), before);
    }

    /// Writes bits MSB first; `ue` encodes Exp-Golomb.
    #[derive(Default)]
    struct BitWriter {
        bits: Vec<u8>,
    }

    impl BitWriter {
        fn bits(&mut self, value: u32, count: u32) -> &mut Self {
            for shift in (0..count).rev() {
                self.bits.push(((value >> shift) & 1) as u8);
            }
            self
        }

        fn ue(&mut self, value: u32) -> &mut Self {
            let code = value + 1;
            let length = 32 - code.leading_zeros();
            self.bits(0, length - 1).bits(code, length)
        }

        fn bytes(&mut self) -> Vec<u8> {
            self.bits(1, 1); // rbsp_stop_one_bit
            while self.bits.len() % 8 != 0 {
                self.bits.push(0);
            }
            self.bits
                .chunks(8)
                .map(|chunk| chunk.iter().fold(0, |byte, bit| (byte << 1) | bit))
                .collect()
        }
    }

    fn sps(profile_idc: u32, vui: Option<(bool, Option<u32>)>) -> Vec<u8> {
        let mut writer = BitWriter::default();
        writer.bits(profile_idc, 8).bits(0, 8).bits(31, 8).ue(0);
        if profile_idc == 100 {
            // chroma 4:2:0, 8-bit, bypass off, scaling matrix with one list
            writer.ue(1).ue(0).ue(0).bits(0, 1).bits(1, 1);
            writer.bits(1, 1).ue(16); // list 0: delta_scale -8 selects the default list
            writer.bits(0, 7);
        }
        writer.ue(0).ue(0).ue(1).ue(4); // frame_num, poc type 0, lsb, refs
        writer.bits(0, 1).ue(79).ue(44).bits(1, 1).bits(1, 1); // 1280x720
        writer.bits(1, 1).ue(0).ue(0).ue(0).ue(4); // crop bottom 8 rows
        match vui {
            None => {
                writer.bits(0, 1);
            }
            Some((full_range, matrix)) => {
                writer
                    .bits(1, 1)
                    .bits(1, 1)
                    .bits(255, 8)
                    .bits(1, 16)
                    .bits(1, 16);
                writer
                    .bits(0, 1)
                    .bits(1, 1)
                    .bits(5, 3)
                    .bits(full_range as u32, 1);
                match matrix {
                    Some(matrix) => {
                        writer.bits(1, 1).bits(1, 8).bits(1, 8).bits(matrix, 8);
                    }
                    None => {
                        writer.bits(0, 1);
                    }
                }
            }
        }
        writer.bytes()
    }

    #[test]
    fn sps_color_signal_reads_vui_range_and_matrix() {
        for profile in [66, 100] {
            assert_eq!(
                sps_color_signal(&sps(profile, Some((false, Some(1))))),
                Some(H264ColorSignal {
                    full_range: false,
                    matrix: Some(H264ColorMatrix::Bt709),
                })
            );
            assert_eq!(
                sps_color_signal(&sps(profile, Some((true, Some(6))))),
                Some(H264ColorSignal {
                    full_range: true,
                    matrix: Some(H264ColorMatrix::Bt601),
                })
            );
            assert_eq!(
                sps_color_signal(&sps(profile, Some((true, None)))),
                Some(H264ColorSignal {
                    full_range: true,
                    matrix: None,
                })
            );
            assert_eq!(
                sps_color_signal(&sps(profile, None)),
                Some(H264ColorSignal::default())
            );
        }
        assert_eq!(sps_color_signal(&[66, 0]), None);
    }

    #[test]
    fn retained_sps_updates_the_color_signal() {
        let mut sets = H264ParameterSets::default();
        assert_eq!(sets.color_signal(), H264ColorSignal::default());
        let mut unit = vec![0, 0, 1, 0x67];
        unit.extend(sps(100, Some((true, Some(1)))));
        sets.retain(&unit).unwrap();
        assert_eq!(
            sets.color_signal(),
            H264ColorSignal {
                full_range: true,
                matrix: Some(H264ColorMatrix::Bt709),
            }
        );
    }

    #[test]
    fn mixed_annex_b_prefixes_retain_the_same_parameter_set_ids() {
        let mut sets = H264ParameterSets::default();
        sets.retain(&[0, 0, 0, 1, 0x68, 0x80, 0, 0, 1, 0x67, 66, 0, 30, 0x80])
            .unwrap();
        let expected = [0, 0, 1, 0x67, 66, 0, 30, 0x80, 0, 0, 1, 0x68, 0x80];
        assert_eq!(sets.replay(), expected);
        sets.retain(&[0, 0, 0, 1, 0x67, 66, 0, 30, 0x80]).unwrap();
        sets.retain(&[0, 0, 1, 0x68, 0x80]).unwrap();
        assert_eq!(sets.replay(), expected);
        sets.retain(&[0, 0, 1, 0x67, 66, 0, 30, 0x80, 0, 0, 0, 1, 0x68, 0x80])
            .unwrap();
        assert_eq!(sets.units.len(), 2);
        let replay = sets.replay();
        let kinds: Vec<u8> = openh264::nal_units(&replay)
            .map(|unit| unit[3] & 0x1f)
            .collect();
        assert_eq!(kinds, [7, 8]);
    }
}
