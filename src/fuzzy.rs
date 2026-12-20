//! あいまい一致。`Cmd+P` の心臓部。
//!
//! 「文字が飛び飛びでも当たる」＝ クエリが対象の**部分列**であればマッチ、という定義。
//! `bstnt` が `Boostnote 終了の件` に当たるのはこの性質による。
//!
//! 総当りの DP なら最適なマッチ位置を選べるが、貪欲法で十分実用になる。
//! 約 1200 件 × 数十文字 × クエリ数文字を毎打鍵で回すので、速いほうを採る。

use std::ops::Range;

#[derive(Debug, Clone)]
pub struct Match {
    /// 大きいほど良い。並び替えにのみ使い、絶対値に意味は無い。
    pub score: i32,
    /// マッチした文字の**バイト範囲**。そのままハイライトに渡せる。
    pub ranges: Vec<Range<usize>>,
}

/// 先頭一致のご褒美。「打ち始めた文字で始まるもの」を最優先したい。
const BONUS_FIRST: i32 = 16;
/// 単語の頭に当たったご褒美。`fx` が `foo-xyz` に当たる類。
const BONUS_WORD_START: i32 = 10;
/// 連続して当たったご褒美。ばらけたマッチより固まったマッチを上に出す。
const BONUS_CONSECUTIVE: i32 = 8;
/// 読み飛ばした分の減点。離れたマッチを下げる。累積しすぎないよう頭打ちにする。
const PENALTY_GAP: i32 = 1;
const PENALTY_GAP_MAX: i32 = 12;

/// `query` が `target` の部分列なら `Some`。大文字小文字は無視する。
///
/// 空クエリは「全部当たる」= スコア 0 で返す。呼び出し側で分岐せずに済む。
pub fn match_query(query: &str, target: &str) -> Option<Match> {
    if query.is_empty() {
        return Some(Match {
            score: 0,
            ranges: Vec::new(),
        });
    }

    // 対象を (元文字列でのバイト範囲, 正規化後の文字) で持つ。
    // 半角カナの濁点合成（ｶ+ﾞ → が）で 2 文字が 1 文字に畳まれることがあるため、
    // 位置は開始バイトではなく範囲で持つ。ハイライトにそのまま渡せる。
    let chars = fold(target);

    let mut score = 0;
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut ti = 0usize; // target 側の走査位置
    let mut last_matched: Option<usize> = None;

    // **クエリ側は集めない。** 位置は使わず 1 パスなめるだけなので `Vec` に要らない。
    // `refilter` はこの関数を打鍵ごとに全ノートへ掛けるので、集めると同じ確保が
    // ノート件数ぶん（約 1200 回）繰り返される。
    for (_, qc) in folded(query) {
        // qc に当たる最初の位置まで進める
        let found = chars[ti..]
            .iter()
            .position(|(_, tc)| *tc == qc)
            .map(|off| ti + off)?; // 見つからなければ即 None（部分列でない）

        // ── 加点 ──
        if found == 0 {
            score += BONUS_FIRST;
        } else if is_word_boundary(&chars, found) {
            score += BONUS_WORD_START;
        }
        if last_matched == Some(found.wrapping_sub(1)) {
            score += BONUS_CONSECUTIVE;
        }

        // ── 減点：読み飛ばした距離 ──
        let skipped = match last_matched {
            Some(prev) => found.saturating_sub(prev + 1),
            None => found,
        } as i32;
        score -= (skipped * PENALTY_GAP).min(PENALTY_GAP_MAX);

        ranges.push(chars[found].0.clone());
        last_matched = Some(found);
        ti = found + 1;
    }

    // 短い対象を優先する。同じだけ当たったなら、余計な文字が少ないほうが狙いに近い。
    score -= (chars.len() as i32) / 8;

    Some(Match { score, ranges })
}

/// `query` が `target` に**連続して**現れる最初の位置（`target` 基準のバイト範囲）。
///
/// **`match_query` と違って飛び飛びは当たらない。** 本文は長いので、部分列一致だと
/// 任意のクエリがほぼ必ず当たってフィルタにならない（21 万文字のノートは
/// ほぼ全ての文字を含む）。「打った語がそのまま本文にある」という素直な意味にする。
///
/// 正規化の規則は `match_query` と共有する（どちらも `folded()` を通る）。
///
/// **空クエリは `None`。** `match_query` の「空は全部当たる」とはわざと非対称にした。
/// こちらは「探した結果ここに当たった」を返す道具で、位置の無い当たりを表せない。
/// 全件を出すのは呼び出し側の仕事。
pub fn contains_query(query: &str, target: &str) -> Option<Range<usize>> {
    let needle: Vec<char> = folded(query).map(|(_, c)| c).collect();
    if needle.is_empty() {
        return None;
    }

    // **対象は 1 パスしかなめない。** 先頭文字が当たった位置でだけ、イテレータを
    // 複製して残りを確かめる。位置ごとにスライスを切り直すと、1 文字進むたびに
    // イテレータの作り直しが乗り、打鍵あたり数ミリ秒の差になる（実測）。
    let mut outer = folded(target);
    while let Some((head, first)) = outer.next() {
        if first != needle[0] {
            continue;
        }
        if let Some((end, _)) = rest_matches(&needle[1..], outer.clone(), head.end) {
            return Some(head.start..end);
        }
    }
    None
}

/// `query` が `target` に連続して現れる位置を**全部**、前から重ならないように返す
/// （ノート内検索。issue 11）。範囲は `target` 基準のバイト範囲。
///
/// 規則は `contains_query` と同じ（`folded()` を通る・空クエリは何も当たらない）。
/// 重ならないのは VS Code・Safari の数え方に合わせたため（`aaa` の中の `aa` は 1 つ）。
pub fn find_all(query: &str, target: &str) -> Vec<Range<usize>> {
    let needle: Vec<char> = folded(query).map(|(_, c)| c).collect();
    let mut hits = Vec::new();
    if needle.is_empty() {
        return hits;
    }

    let mut outer = folded(target);
    while let Some((head, first)) = outer.next() {
        if first != needle[0] {
            continue;
        }
        if let Some((end, after)) = rest_matches(&needle[1..], outer.clone(), head.end) {
            hits.push(head.start..end);
            // 一致の後ろから続ける（重ねない）。
            outer = after;
        }
    }
    hits
}

/// 先頭 1 文字が当たった後、残りの `rest` が `chars` に続くか。
/// 当たれば (一致の終端, 一致の直後から読むイテレータ) を返す。
fn rest_matches<'a>(
    rest: &[char],
    mut chars: Folded<'a>,
    mut end: usize,
) -> Option<(usize, Folded<'a>)> {
    for &want in rest {
        match chars.next() {
            Some((range, c)) if c == want => end = range.end,
            _ => return None,
        }
    }
    Some((end, chars))
}

/// 抜粋で一致箇所の手前に見せる文字数。前後の文脈が無いと「なぜ当たったか」が読めない。
const SNIPPET_LEAD_CHARS: usize = 12;
/// 抜粋の最大文字数。パレットの幅（640px）に収まる目安。
const SNIPPET_MAX_CHARS: usize = 60;

/// 一致箇所の周りを 1 行ぶん切り出す。返すのは (抜粋, **抜粋基準**の一致範囲)。
///
/// **行をまたがない。** パレットの行の高さは全行で同じでなければならず
/// （スクロール追従が相対オフセットで効いている）、改行が入ると崩れる。
///
/// 切った側には `…` を付ける。付けないと「途中から始まる文字列」が壊れて見える。
/// 文字数で数えて歩くので、切り口が文字境界を割ることはない。
pub fn snippet(raw: &str, hit: Range<usize>) -> (String, Range<usize>) {
    // 一致を含む 1 行へ切り詰める。CRLF のファイルは行末に `\r` が残るので落とす。
    let line_start = raw[..hit.start].rfind('\n').map_or(0, |i| i + 1);
    let line_end = raw[hit.end..].find('\n').map_or(raw.len(), |i| hit.end + i);
    let line = &raw[line_start..line_end];
    let line = line.strip_suffix('\r').unwrap_or(line);

    let hit_start = (hit.start - line_start).min(line.len());
    let hit_end = (hit.end - line_start).min(line.len());

    // 一致の手前へ 12 文字ぶん戻る。文字単位で歩くので境界は割れない。
    let start = line[..hit_start]
        .char_indices()
        .rev()
        .take(SNIPPET_LEAD_CHARS)
        .last()
        .map_or(hit_start, |(i, _)| i);
    // そこから 60 文字ぶん取る。一致自体が上限より長くても同じ歩き方で切る。
    let end = line[start..]
        .char_indices()
        .nth(SNIPPET_MAX_CHARS)
        .map_or(line.len(), |(i, _)| start + i);

    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    // 先頭に付けた `…` のぶんだけ、一致の位置が後ろへずれる。
    let lead = out.len();
    out.push_str(&line[start..end]);
    if end < line.len() {
        out.push('…');
    }

    let range = (lead + hit_start - start)..(lead + hit_end.min(end) - start);
    (out, range)
}

/// 文字列を (バイト範囲, 正規化済み文字) の列として**その場で**返す。
///
/// 半角カナの濁点・半濁点（ﾞ ﾟ）は直前の文字と合成する（ｶ+ﾞ → が）。
/// 合成できたときは範囲が元の 2 文字分に広がるので、ハイライトも自然に繋がる。
///
/// **正規化の規則はここが唯一の実装。** `fold()` はこれを集めただけで、
/// 本文検索（`contains_query`）はこれを直接回して確保をゼロにする。
/// 規則が 2 か所に分かれると、タイトルと本文で当たり方がずれる。
fn folded(s: &str) -> Folded<'_> {
    Folded {
        inner: s.char_indices(),
    }
}

/// `Clone` するのは `contains_query` が「この位置から先を試す」を巻き戻さずにやるため。
///
/// `Peekable` ではなく生の `CharIndices` を持つ。先読みは濁点のときにしか要らず、
/// `CharIndices` の複製はスライスとオフセットの複写で済む。
#[derive(Clone)]
struct Folded<'a> {
    inner: std::str::CharIndices<'a>,
}

impl Iterator for Folded<'_> {
    type Item = (Range<usize>, char);

    fn next(&mut self) -> Option<Self::Item> {
        let (i, c) = self.inner.next()?;
        let mut range = i..i + c.len_utf8();
        let mut ch = lower(c);
        // 濁点は**次に**来るので先読みする。畳めたぶん範囲の end だけ伸ばす。
        //
        // **先読みするのは濁点が付きうる文字だけ。** `peek()` は Peekable の内部状態を
        // 触るので、全文字で呼ぶと本文走査（1 打鍵で数百万文字）に効いてくる。
        if can_voice(ch) {
            let mut ahead = self.inner.clone();
            if let Some((j, mark)) = ahead.next()
                && matches!(mark, '\u{FF9E}' | '\u{FF9F}')
                && let Some(voiced) = voice(ch, mark == '\u{FF9F}')
            {
                range.end = j + mark.len_utf8();
                ch = voiced;
                self.inner = ahead;
            }
        }
        Some((range, ch))
    }
}

/// `folded()` を集めたもの。位置で引きたい `match_query` はこちらを使う。
fn fold(s: &str) -> Vec<(Range<usize>, char)> {
    folded(s).collect()
}

/// 濁点・半濁点が付きうる文字か。**先読みするかどうかの足切りにだけ使う。**
/// `voice()` が `Some` を返す範囲を覆っていればよく、濁音自体を含んでも害はない
/// （その場合は `voice()` が `None` を返して合成されない）。
fn can_voice(c: char) -> bool {
    matches!(c, '\u{3046}' | '\u{304B}'..='\u{3068}' | '\u{306F}'..='\u{307B}')
}

/// ひらがな1文字に濁点（semi=false）/ 半濁点（semi=true）を付ける。付かない文字は None。
/// ひらがなブロックは清音の直後に濁音（は→ば）、その次に半濁音（ぱ）が並ぶ。
fn voice(c: char, semi: bool) -> Option<char> {
    if semi {
        return matches!(c, 'は' | 'ひ' | 'ふ' | 'へ' | 'ほ')
            .then(|| char::from_u32(c as u32 + 2))
            .flatten();
    }
    match c {
        'か' | 'き' | 'く' | 'け' | 'こ' | 'さ' | 'し' | 'す' | 'せ' | 'そ' | 'た' | 'ち'
        | 'つ' | 'て' | 'と' | 'は' | 'ひ' | 'ふ' | 'へ' | 'ほ' => {
            char::from_u32(c as u32 + 1)
        }
        'う' => Some('ゔ'),
        _ => None,
    }
}

/// 半角カナ（U+FF66..=U+FF9D）→ ひらがな。濁点合成は fold 側でやる。
const HALFWIDTH_KANA: [char; 56] = [
    'を', 'ぁ', 'ぃ', 'ぅ', 'ぇ', 'ぉ', 'ゃ', 'ゅ', 'ょ', 'っ', 'ー', 'あ', 'い', 'う', 'え', 'お',
    'か', 'き', 'く', 'け', 'こ', 'さ', 'し', 'す', 'せ', 'そ', 'た', 'ち', 'つ', 'て', 'と', 'な',
    'に', 'ぬ', 'ね', 'の', 'は', 'ひ', 'ふ', 'へ', 'ほ', 'ま', 'み', 'む', 'め', 'も', 'や', 'ゆ',
    'よ', 'ら', 'り', 'る', 'れ', 'ろ', 'わ', 'ん',
];

/// 比較用に1文字を均す。**全角→半角に加えて、かなも一つの表記に寄せる。**
///
/// 日本語入力モードのまま数字や英字を打つと全角（`６０` `Ａ`）になり、
/// タイトル側はほぼ半角なので素朴に比較すると一件も当たらない
/// （実際「1 や 60 に反応しない」という形で表面化した）。
/// カタカナ⇄ひらがな・半角カナも、IME の状態や書いた時の気分で揺れるだけで
/// 検索する人にとっては同じ文字。全部ひらがなに畳んで比較する。
fn lower(c: char) -> char {
    // **ASCII は Unicode テーブルを引かない。** `to_lowercase()` は多対一の写像を
    // 扱えるぶん重く、本文走査（1 打鍵で数百万文字）ではこれが支配項になる。
    // ASCII の範囲では `to_ascii_lowercase()` と結果が完全に一致する。
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    let c = match c {
        // 全角 ASCII（！..～ = U+FF01..U+FF5E）は 0xFEE0 引くと半角 ASCII になる。
        '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
        // 全角スペースも半角に寄せる。
        '\u{3000}' => ' ',
        // カタカナ（ァ..ヶ）→ ひらがな。0x60 引くだけで対応が取れる。
        '\u{30A1}'..='\u{30F6}' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
        // 半角カナ → ひらがな。
        '\u{FF66}'..='\u{FF9D}' => HALFWIDTH_KANA[(c as u32 - 0xFF66) as usize],
        other => other,
    };
    // かな・漢字には大文字小文字の対応が存在しない。実データは日本語が主体なので、
    // ここで抜けるとテーブル参照がほぼ消える。
    if matches!(c, '\u{3040}'..='\u{30FF}' | '\u{4E00}'..='\u{9FFF}') {
        return c;
    }
    c.to_lowercase().next().unwrap_or(c)
}

/// 単語の先頭か。**区切り文字の直後だけ**を見る。
/// 日本語には単語境界がほぼ無いので、実質的には連続ボーナスが効く。
///
/// camelCase の切れ目（`prev.is_lowercase() && cur.is_uppercase()`）も見ていたが、
/// **原理的に到達しないので落とした。** ここへ渡る `chars` は `fold()` が `lower()` を
/// 通したあとの文字で、大文字は残っていない。判定に要る情報を、判定の前に潰していた。
fn is_word_boundary(chars: &[(Range<usize>, char)], i: usize) -> bool {
    if i == 0 {
        return true;
    }
    let prev = chars[i - 1].1;
    matches!(prev, ' ' | '-' | '_' | '/' | '.' | '(' | '[' | '、' | '・')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subsequence_matches() {
        assert!(match_query("bstnt", "Boostnote 終了の件").is_some());
        assert!(match_query("xyz", "Boostnote").is_none());
    }

    #[test]
    fn japanese_matches() {
        assert!(match_query("移行メモ", "ブーストノート移行メモ").is_some());
    }

    /// 日本語入力モードのまま打つと全角になる。ここが当たらないと
    /// 「数字で検索できない」という形で壊れる（実際に踏んだ）。
    #[test]
    fn fullwidth_query_matches_halfwidth_target() {
        assert!(match_query("６０", "60分で学ぶ最新Webフロントエンド").is_some());
        assert!(match_query("１", "1 Billion Row Challenge (1BRC)").is_some());
        assert!(match_query("ＬＬＭ", "1-bit LLM / Ternary LLM").is_some());
    }

    /// 逆向き（半角クエリ・全角タイトル）も当たること。
    #[test]
    fn halfwidth_query_matches_fullwidth_target() {
        assert!(match_query("60", "６０分で学ぶ").is_some());
    }

    /// カタカナ⇄ひらがな・半角カナは同じ文字として当たること。
    /// 濁点付き半角カナ（ﾎﾞ = 2文字）も合成して1文字（ぼ）として扱う。
    #[test]
    fn kana_variants_match() {
        assert!(match_query("ぶーすと", "Boostnote ブースト移行").is_some());
        assert!(match_query("ブースト", "ぶーすとのメモ").is_some());
        assert!(match_query("ﾎﾞｰﾄ", "ボート競技").is_some());
        assert!(match_query("ぼーと", "ﾎﾞｰﾄの写真").is_some());
        assert!(match_query("ぱん", "ﾊﾟﾝの店").is_some());
    }

    /// **部分列は本文の一致にしない。** この設計の核。
    ///
    /// タイトルは飛び飛びで当ててよいが、本文で同じことをすると
    /// 21 万文字のノートがほぼ全てのクエリに当たり、フィルタとして機能しない。
    /// 方式を取り違えたら必ずここが落ちる。
    #[test]
    fn a_subsequence_is_not_a_body_match() {
        assert!(match_query("bstnt", "Boostnote 終了の件").is_some());
        assert!(contains_query("bstnt", "Boostnote 終了の件").is_none());
    }

    /// 連続一致は最初の出現を返し、その範囲が元の文字列を正しく切り出すこと。
    #[test]
    fn contains_query_returns_the_first_occurrence() {
        let target = "iced の text_editor と iced の scrollable";
        let range = contains_query("iced", target).unwrap();
        assert_eq!(range, 0..4);
        assert_eq!(target.get(range), Some("iced"));

        let target = "前置き。ここに iced がある";
        let range = contains_query("iced", target).unwrap();
        assert_eq!(target.get(range.clone()), Some("iced"));
        assert!(range.start > 0, "先頭以外の位置を返せていない");
    }

    /// 正規化の規則がタイトル側と同じであること。
    #[test]
    fn body_matching_normalizes_like_titles() {
        // 全角クエリ → 半角本文、およびその逆。
        assert!(contains_query("６０", "60 分で学ぶ").is_some());
        assert!(contains_query("60", "６０分で学ぶ").is_some());
        // カタカナ ⇄ ひらがな。
        assert!(contains_query("ブースト", "ぶーすとの記録").is_some());
        // 半角カナの濁点は 2 文字を 1 文字に畳み、範囲は 2 文字ぶんを覆う。
        let range = contains_query("ぼ", "ﾎﾞｰﾄ").unwrap();
        assert_eq!(range, 0..6);
    }

    /// 空クエリは当たらないこと（`match_query` とわざと非対称）。
    #[test]
    fn an_empty_query_does_not_match_a_body() {
        assert!(contains_query("", "なんでも書いてある本文").is_none());
        // タイトル側は逆に「全部当たる」。この非対称は意図したもの。
        assert!(match_query("", "なんでも書いてある本文").is_some());
    }

    /// ノート内検索（issue 11）: 一致を前から全部、**元の文字列のバイト範囲**で返すこと。
    /// `move_to` の列はバイト位置なので、日本語の範囲がずれるとジャンプ先が壊れる。
    #[test]
    fn find_all_returns_every_occurrence_as_byte_ranges() {
        let target = "墨と墨汁と墨";
        let hits = find_all("墨", target);
        assert_eq!(hits, vec![0..3, 6..9, 15..18]);
        for hit in &hits {
            assert_eq!(&target[hit.clone()], "墨");
        }
        assert_eq!(find_all("墨汁", target), vec![6..12]);
        assert!(find_all("硯", target).is_empty());
        assert!(find_all("", target).is_empty(), "空クエリは当たらない（contains_query と同じ）");
    }

    /// 一致は重ならない。`aaa` から `aa` を探すと 1 つ（VS Code・Safari と同じ数え方）。
    #[test]
    fn find_all_does_not_overlap() {
        assert_eq!(find_all("aa", "aaaa"), vec![0..2, 2..4]);
        assert_eq!(find_all("aa", "aaa"), vec![0..2]);
    }

    /// 正規化の規則はパレットの本文検索（`contains_query`）と同じであること。
    #[test]
    fn find_all_normalizes_like_contains_query() {
        assert_eq!(find_all("iced", "Iced と ICED"), vec![0..4, 9..13]);
        assert_eq!(find_all("ぼ", "ﾎﾞｰﾄとぼ"), vec![0..6, 15..18]);
    }

    /// 抜粋は 1 行に収まり、切った側に `…` が付き、範囲がそのぶんずれること。
    #[test]
    fn snippet_stays_on_one_line_and_marks_what_it_cut() {
        let raw = "---\ntitle: メモ\n---\n\n前の行。\nここに iced のことが書いてある。\n次の行。\n";
        let hit = contains_query("iced", raw).unwrap();
        let (text, range) = snippet(raw, hit);

        assert!(!text.contains('\n'), "抜粋が行をまたいでいる: {text:?}");
        assert_eq!(text.get(range), Some("iced"), "範囲が一致箇所を指していない");
        assert!(!text.contains("前の行"), "前の行を巻き込んでいる: {text:?}");
        assert!(!text.contains("次の行"), "次の行を巻き込んでいる: {text:?}");
    }

    /// 行の先頭に当たったときは `…` を付けず、範囲もずらさないこと。
    /// （0 から遡ろうとしてアンダーフローしない、という確認でもある）
    #[test]
    fn snippet_at_the_start_of_a_line_has_no_leading_ellipsis() {
        let raw = "iced のことが書いてある";
        let hit = contains_query("iced", raw).unwrap();
        let (text, range) = snippet(raw, hit);

        assert!(!text.starts_with('…'));
        assert_eq!(range, 0..4);
        assert_eq!(text.get(range), Some("iced"));
    }

    /// 手前が長いときは `…` が付き、範囲が 3 バイト（`…` のぶん）ずれること。
    #[test]
    fn snippet_shifts_the_range_by_the_leading_ellipsis() {
        let raw = "あ".repeat(40) + "iced";
        let hit = contains_query("iced", &raw).unwrap();
        let (text, range) = snippet(&raw, hit);

        assert!(text.starts_with('…'), "先頭を切ったのに … が無い: {text:?}");
        assert_eq!(range.start, "…".len() + SNIPPET_LEAD_CHARS * "あ".len());
        assert_eq!(text.get(range), Some("iced"));
    }

    /// CRLF のファイルでも行末の `\r` が抜粋に残らないこと。
    #[test]
    fn snippet_drops_the_carriage_return() {
        let raw = "---\r\ntitle: メモ\r\n---\r\n\r\nここに iced がある\r\n次の行\r\n";
        let hit = contains_query("iced", raw).unwrap();
        let (text, _) = snippet(raw, hit);

        assert!(!text.contains('\r'), "\\r が残っている: {text:?}");
        assert!(!text.contains("次の行"));
    }

    /// 末尾に改行が無いファイルでも切り出せること。
    #[test]
    fn snippet_handles_a_file_without_a_trailing_newline() {
        let raw = "最後の行に iced がある";
        let hit = contains_query("iced", raw).unwrap();
        let (text, range) = snippet(raw, hit);
        assert_eq!(text.get(range), Some("iced"));
    }

    /// 一致そのものが上限より長いときも、切り口が文字境界を割らないこと。
    #[test]
    fn snippet_truncates_a_match_longer_than_the_limit() {
        let long = "あ".repeat(SNIPPET_MAX_CHARS * 2);
        let hit = contains_query(&long, &long).unwrap();
        let (text, range) = snippet(&long, hit);

        // 切っても文字列として成立していること（バイト境界を割ると String が作れない）。
        assert!(text.chars().count() <= SNIPPET_MAX_CHARS + 1, "上限を超えている");
        assert!(text.get(range).is_some(), "範囲が文字境界を割っている");
    }

    /// 畳み込みの結果を (バイト範囲, 正規化後の文字) の列として固定する。
    ///
    /// **正規化の規則はここが唯一の実装で、タイトル検索も本文検索もここを通る。**
    /// リファクタで静かにずれると、両方の当たり方が同時に変わる。
    #[test]
    fn folding_keeps_byte_ranges_aligned() {
        let got: Vec<_> = folded("ﾊﾟnＡあ").collect();
        assert_eq!(
            got,
            vec![
                (0..6, 'ぱ'),  // ﾊ(3) + ﾟ(3) を 1 文字に畳み、範囲は 2 文字ぶん
                (6..7, 'n'),
                (7..10, 'a'), // 全角 Ａ → 半角 a
                (10..13, 'あ'),
            ]
        );
    }

    /// 濁点合成のハイライト範囲は半角カナ2文字分をひとつながりで覆うこと。
    #[test]
    fn halfwidth_dakuten_highlight_spans_both_chars() {
        let m = match_query("ぼ", "ﾎﾞｰﾄ").unwrap();
        // ﾎ(3byte) + ﾞ(3byte) = 0..6
        assert_eq!(m.ranges, vec![0..6]);
    }

    #[test]
    fn prefix_scores_higher_than_scattered() {
        let prefix = match_query("boo", "Boostnote").unwrap();
        let scattered = match_query("boo", "abcbdoeo").unwrap();
        assert!(prefix.score > scattered.score);
    }
}
