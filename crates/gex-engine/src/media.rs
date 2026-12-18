use super::*;

// Keep original attachment numbers for the brief. Several attachments may
// point to one physical image. Never omit a distinct image from a fresh run.
pub(super) fn unique(media: &[Vec<u8>]) -> (Vec<&[u8]>, Vec<usize>) {
    let mut images: Vec<&[u8]> = vec![];
    let mut numbers = vec![];
    for image in media {
        let index = images
            .iter()
            .position(|v| *v == image.as_slice())
            .unwrap_or_else(|| {
                images.push(image);
                images.len() - 1
            });
        numbers.push(index + 1);
    }
    (images, numbers)
}

pub(super) fn remap(payload: &mut Value, numbers: &[usize]) -> Result<()> {
    let media = payload["media"]
        .as_array_mut()
        .filter(|a| a.len() == numbers.len())
        .ok_or("MEDIA_UNAVAILABLE")?;
    for (row, index) in media.iter_mut().zip(numbers) {
        row["attachment"] = row["image"].clone();
        row["image"] = json!(index);
    }
    payload["media_key"] =
        json!("attachment 为原附图号，image 为本轮图片序号，相同内容只发送一次。");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identical_images_keep_their_original_numbers() {
        let source = vec![vec![1], vec![1], vec![2]];
        let (images, ids) = unique(&source);
        assert_eq!(images, vec![&[1], &[2]]);
        let mut payload = json!({"media":[{"image":1},{"image":2},{"image":3}]});
        remap(&mut payload, &ids).unwrap();
        assert_eq!(payload["media"][1], json!({"attachment":2,"image":1}));
        assert_eq!(payload["media"][2], json!({"attachment":3,"image":2}));
    }
}
