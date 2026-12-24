//! Limits for the NBT files of a game.

/// Check a named NBT compound without letting untrusted nesting consume the call stack.
pub(crate) fn check_nbt_depth(mut data: &[u8]) -> Option<()> {
    use fastnbt::Tag;
    enum Container {
        Compound,
        List(Tag, usize),
    }
    fn take<const N: usize>(data: &mut &[u8]) -> Option<[u8; N]> {
        let (head, rest) = data.split_first_chunk::<N>()?;
        *data = rest;
        Some(*head)
    }
    fn length(data: &mut &[u8]) -> Option<usize> {
        usize::try_from(i32::from_be_bytes(take(data)?)).ok()
    }
    fn skip_string(data: &mut &[u8]) -> Option<()> {
        let len = usize::from(u16::from_be_bytes(take(data)?));
        *data = data.get(len..)?;
        Some(())
    }

    if Tag::try_from(take::<1>(&mut data)?[0]).ok()? != Tag::Compound {
        return None;
    }
    skip_string(&mut data)?;
    let mut stack = vec![Container::Compound];
    while let Some(parent) = stack.last_mut() {
        let tag = match parent {
            Container::Compound => {
                let tag = Tag::try_from(take::<1>(&mut data)?[0]).ok()?;
                if tag == Tag::End {
                    stack.pop();
                    continue;
                }
                skip_string(&mut data)?;
                tag
            }
            Container::List(_, 0) => {
                stack.pop();
                continue;
            }
            Container::List(tag, left) => {
                *left -= 1;
                *tag
            }
        };
        let size = match tag {
            Tag::End => return None,
            Tag::Byte => 1,
            Tag::Short => 2,
            Tag::Int | Tag::Float => 4,
            Tag::Long | Tag::Double => 8,
            Tag::ByteArray => length(&mut data)?,
            Tag::IntArray => length(&mut data)?.checked_mul(4)?,
            Tag::LongArray => length(&mut data)?.checked_mul(8)?,
            Tag::String => usize::from(u16::from_be_bytes(take(&mut data)?)),
            Tag::Compound | Tag::List => {
                if stack.len() >= 64 {
                    return None;
                }
                let container = if tag == Tag::Compound {
                    Container::Compound
                } else {
                    let item = Tag::try_from(take::<1>(&mut data)?[0]).ok()?;
                    Container::List(item, length(&mut data)?)
                };
                stack.push(container);
                continue;
            }
        };
        data = data.get(size..)?;
    }
    Some(())
}
