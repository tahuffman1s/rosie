//! Markdown to a small block model (pulldown-cmark events in, blocks out).

use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag, TagEnd};

/// A run of text with one inline style.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub link: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Inline {
    Span(Span),
    /// A hard line break.
    Break,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Paragraph(Vec<Inline>),
    Heading(u8, Vec<Inline>),
    Code(String),
    Rule,
    Quote(Vec<Block>),
    List { start: Option<u64>, items: Vec<Vec<Block>> },
}

#[derive(PartialEq)]
enum Kind {
    Root,
    Quote,
    Item,
    List,
}

struct Frame {
    kind: Kind,
    blocks: Vec<Block>,
    items: Vec<Vec<Block>>,
    start: Option<u64>,
}

impl Frame {
    fn new(kind: Kind) -> Self {
        Frame { kind, blocks: Vec::new(), items: Vec::new(), start: None }
    }
}

pub fn parse(md: &str) -> Vec<Block> {
    let mut stack = vec![Frame::new(Kind::Root)];
    let mut inl: Vec<Inline> = Vec::new();
    let (mut bold, mut italic, mut link) = (0u32, 0u32, 0u32);
    let mut link_start: Vec<(usize, String)> = Vec::new();
    let mut code: Option<String> = None;

    fn flush(stack: &mut [Frame], inl: &mut Vec<Inline>, heading: Option<u8>) {
        if inl.is_empty() {
            return;
        }
        let v = std::mem::take(inl);
        let top = stack.last_mut().unwrap();
        top.blocks.push(match heading {
            Some(l) => Block::Heading(l, v),
            None => Block::Paragraph(v),
        });
    }

    for ev in Parser::new(md) {
        let span = |text: &str, code: bool, b: u32, i: u32, l: u32| {
            Inline::Span(Span { text: text.to_string(), bold: b > 0, italic: i > 0, code, link: l > 0 })
        };
        match ev {
            Event::Start(tag) => match tag {
                Tag::Paragraph | Tag::Heading { .. } => flush(&mut stack, &mut inl, None),
                Tag::BlockQuote(_) => {
                    flush(&mut stack, &mut inl, None);
                    stack.push(Frame::new(Kind::Quote));
                }
                Tag::List(n) => {
                    flush(&mut stack, &mut inl, None);
                    let mut f = Frame::new(Kind::List);
                    f.start = n;
                    stack.push(f);
                }
                Tag::Item => {
                    flush(&mut stack, &mut inl, None);
                    stack.push(Frame::new(Kind::Item));
                }
                Tag::CodeBlock(k) => {
                    flush(&mut stack, &mut inl, None);
                    let _ = matches!(k, CodeBlockKind::Fenced(_));
                    code = Some(String::new());
                }
                Tag::Emphasis => italic += 1,
                Tag::Strong => bold += 1,
                Tag::Link { dest_url, .. } => {
                    link += 1;
                    link_start.push((inl.len(), dest_url.to_string()));
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph => flush(&mut stack, &mut inl, None),
                TagEnd::Heading(l) => flush(&mut stack, &mut inl, Some(l as u8)),
                TagEnd::BlockQuote(_) => {
                    flush(&mut stack, &mut inl, None);
                    let f = stack.pop().unwrap();
                    stack.last_mut().unwrap().blocks.push(Block::Quote(f.blocks));
                }
                TagEnd::Item => {
                    flush(&mut stack, &mut inl, None);
                    let f = stack.pop().unwrap();
                    if let Some(l) = stack.last_mut().filter(|l| l.kind == Kind::List) {
                        l.items.push(f.blocks);
                    }
                }
                TagEnd::List(_) => {
                    let f = stack.pop().unwrap();
                    stack.last_mut().unwrap().blocks.push(Block::List { start: f.start, items: f.items });
                }
                TagEnd::CodeBlock => {
                    let s = code.take().unwrap_or_default();
                    stack.last_mut().unwrap().blocks.push(Block::Code(s));
                }
                TagEnd::Emphasis => italic = italic.saturating_sub(1),
                TagEnd::Strong => bold = bold.saturating_sub(1),
                TagEnd::Link => {
                    link = link.saturating_sub(1);
                    if let Some((at, url)) = link_start.pop() {
                        if inl.len() == at {
                            inl.push(span(&url, false, bold, italic, 1));
                        }
                    }
                }
                _ => {}
            },
            Event::Text(t) | Event::Html(t) | Event::InlineHtml(t) => match code.as_mut() {
                Some(c) => c.push_str(&t),
                None => inl.push(span(&t, false, bold, italic, link)),
            },
            Event::Code(t) => inl.push(span(&t, true, bold, italic, link)),
            Event::SoftBreak => inl.push(span(" ", false, bold, italic, link)),
            Event::HardBreak => inl.push(Inline::Break),
            Event::Rule => {
                flush(&mut stack, &mut inl, None);
                stack.last_mut().unwrap().blocks.push(Block::Rule);
            }
            Event::TaskListMarker(done) => inl.push(span(if done { "[x] " } else { "[ ] " }, false, 0, 0, 0)),
            _ => {}
        }
    }
    flush(&mut stack, &mut inl, None);
    stack.swap_remove(0).blocks
}
