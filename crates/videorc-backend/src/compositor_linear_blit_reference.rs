//! The resized camera on the processor as it was before engine plan 9 (W211),
//! word for word: the reference the row loops must match byte for byte.
use super::*;

#[inline(always)]
pub(super) fn read_source_rgba_linear(
    source: &RgbaSource<'_>,
    column: LinearTap,
    row: LinearTap,
) -> (u8, u8, u8, u8) {
    let top_left = read_source_rgba(source, column.first, row.first);
    let top_right = read_source_rgba(source, column.second, row.first);
    let bottom_left = read_source_rgba(source, column.first, row.second);
    let bottom_right = read_source_rgba(source, column.second, row.second);
    let (wx, wy) = (u32::from(column.weight), u32::from(row.weight));
    let channel = |tl: u8, tr: u8, bl: u8, br: u8| -> u8 {
        let top = u32::from(tl) * (256 - wx) + u32::from(tr) * wx;
        let bottom = u32::from(bl) * (256 - wx) + u32::from(br) * wx;
        ((top * (256 - wy) + bottom * wy + (1 << 15)) >> 16) as u8
    };
    (
        channel(top_left.0, top_right.0, bottom_left.0, bottom_right.0),
        channel(top_left.1, top_right.1, bottom_left.1, bottom_right.1),
        channel(top_left.2, top_right.2, bottom_left.2, bottom_right.2),
        channel(top_left.3, top_right.3, bottom_left.3, bottom_right.3),
    )
}

pub(super) fn blit_linear_rgba_to_yuv420p(
    source: &RgbaSource<'_>,
    dest: &mut [u8],
    (canvas_width, canvas_height): (usize, usize),
    fit: &SourceFit,
    options: SourceRenderOptions,
    (draw_left, draw_top, draw_right, draw_bottom): (usize, usize, usize, usize),
    write_black: bool,
) {
    let y_len = canvas_width * canvas_height;
    let uv_width = canvas_width.div_ceil(2);
    let uv_height = canvas_height.div_ceil(2);
    let graded = |r: u8, g: u8, b: u8| camera_look_rgb(r, g, b, options.camera_look);
    let uv_top = draw_top / 2;
    let uv_bottom = draw_bottom.div_ceil(2).min(uv_height);
    let masked = options.mask != SceneMask::None;
    let mask_tester = source_mask_tester(options.mask, fit);
    let column_tap = |dest_x: usize| {
        linear_source_tap(
            dest_x as u32,
            fit.x,
            fit.width,
            fit.source_x,
            fit.source_width,
            source.width,
            options.mirror_x,
        )
    };
    let row_tap = |dest_y: usize| {
        linear_source_tap(
            dest_y as u32,
            fit.y,
            fit.height,
            fit.source_y,
            fit.source_height,
            source.height,
            false,
        )
    };
    let luma_columns = (draw_left..draw_right).map(column_tap).collect::<Vec<_>>();
    let (y_plane, chroma_planes) = dest.split_at_mut(y_len);
    let (u_plane, v_plane) = chroma_planes.split_at_mut(uv_width * uv_height);
    // Legacy chroma samples the even canvas coordinate. If the fitted box
    // starts on an odd coordinate, that first block's sample is outside it
    // and must keep its original chroma.
    y_plane[uv_top * 2 * canvas_width..draw_bottom * canvas_width]
        .par_chunks_mut(2 * canvas_width)
        .zip(u_plane[uv_top * uv_width..uv_bottom * uv_width].par_chunks_mut(uv_width))
        .zip(v_plane[uv_top * uv_width..uv_bottom * uv_width].par_chunks_mut(uv_width))
        .enumerate()
        .for_each(|(row_pair, ((luma_rows, u_row), v_row))| {
            let pair_top = (uv_top + row_pair) * 2;
            for (row_offset, y_row) in luma_rows.chunks_mut(canvas_width).enumerate() {
                let dest_y = pair_top + row_offset;
                if dest_y < draw_top {
                    continue;
                }
                let Some(source_row) = row_tap(dest_y) else {
                    continue;
                };
                for (column, (output, source_column)) in y_row[draw_left..draw_right]
                    .iter_mut()
                    .zip(&luma_columns)
                    .enumerate()
                {
                    let dest_x = draw_left + column;
                    if masked && !mask_tester.allows(dest_x, dest_y) {
                        continue;
                    }
                    let Some(source_column) = *source_column else {
                        continue;
                    };
                    let (r, g, b, a) = read_source_rgba_linear(source, source_column, source_row);
                    let writes_chroma = row_offset == 0 && dest_x.is_multiple_of(2);
                    if a >= 16 {
                        let (r, g, b) = graded(r, g, b);
                        *output = rgb_to_y(r, g, b);
                        if writes_chroma {
                            (u_row[dest_x / 2], v_row[dest_x / 2]) = rgb_to_uv(r, g, b);
                        }
                    } else if write_black {
                        *output = 16;
                        if writes_chroma {
                            (u_row[dest_x / 2], v_row[dest_x / 2]) = (128, 128);
                        }
                    }
                }
            }
        });
}
