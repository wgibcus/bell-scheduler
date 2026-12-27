use chrono::{Datelike, Local, NaiveDate};
use std::{io, process::Command, sync::mpsc};

pub(crate) type Dates = [(String, String); 4];

pub(crate) fn fetch(state: usize) -> mpsc::Receiver<io::Result<Dates>> {
    let (send, receive) = mpsc::channel();
    let year = Local::now().year();
    std::thread::spawn(move || {
        let result = Command::new(r"C:\Windows\System32\curl.exe")
            .args(["-q","--fail", "--silent", "--show-error", "--location", "--proto", "=https",
                "--proto-redir", "=https", "--max-time", "12", "--max-filesize", "4194304", &url(state)])
            .output()
            .map_err(|error| io::Error::other(format!("Could not fetch school term dates. {error}")))
            .and_then(|output| {
                if !output.status.success() {
                    return Err(io::Error::other("Could not fetch school term dates. Check the internet connection and try again."));
                }
                let page=String::from_utf8_lossy(&output.stdout);
                if state==0{parse(&page,year)}else{regional(&page,year,state)}
            });
        let _ = send.send(result);
    });
    receive
}

fn parse(html: &str, year: i32) -> io::Result<Dates> {
    let title = format!("{year} victorian school term dates");
    let mut previous_end = None;
    let unavailable = || {
        io::Error::other(format!(
            "Could not find all four Victorian school terms for {year}. Enter the dates manually."
        ))
    };
    let mut remaining = html;
    while let Some((before, table)) = remaining.split_once("<table") {
        let Some((table, after)) = table.split_once("</table>") else {
            break;
        };
        remaining = after;
        let caption = elements(table, "caption").next().map(plain_text);
        let nearby_heading = ["h2", "h3", "h4"]
            .into_iter()
            .filter_map(|tag| before.rfind(&format!("<{tag}")).map(|offset| (offset, tag)))
            .max_by_key(|&(offset, _)| offset)
            .and_then(|(offset, tag)| elements(&before[offset..], tag).next())
            .map(plain_text);
        if !caption
            .as_deref()
            .is_some_and(|caption| caption.to_ascii_lowercase().contains(&title))
            && !nearby_heading
                .as_deref()
                .is_some_and(|heading| heading.to_ascii_lowercase().contains(&title))
        {
            continue;
        }
        let mut dates = [None; 4];
        for row in elements(table, "tr") {
            let columns = cells(row);
            let [label, start, finish] = columns.as_slice() else {
                continue;
            };
            let Some(index) = label
                .to_ascii_lowercase()
                .strip_prefix("term ")
                .and_then(|term| term.parse::<usize>().ok())
                .filter(|term| (1..=4).contains(term))
            else {
                continue;
            };
            let start = start
                .split_once("students start")
                .map_or(start.as_str(), |(_, students)| students);
            let first = date(start, year).ok_or_else(unavailable)?;
            let last = date(finish, year).ok_or_else(unavailable)?;
            if first > last || dates[index - 1].replace((first, last)).is_some() {
                return Err(unavailable());
            }
        }
        if dates.iter().all(Option::is_some) {
            let mut out = Dates::default();
            for (i, (first, last)) in dates.into_iter().flatten().enumerate() {
                if previous_end.is_some_and(|previous| first <= previous) {
                    return Err(unavailable());
                }
                out[i] = (first.to_string(), last.to_string());
                previous_end = Some(last);
            }
            return Ok(out);
        }
    }
    Err(unavailable())
}

fn elements<'a>(mut html: &'a str, tag: &str) -> impl Iterator<Item = &'a str> {
    let opening = format!("<{tag}");
    let closing = format!("</{tag}>");
    std::iter::from_fn(move || {
        let (_, tail) = html.split_once(&opening)?;
        let (_, tail) = tail.split_once('>')?;
        let (body, rest) = tail.split_once(&closing)?;
        html = rest;
        Some(body)
    })
}

fn cells(row: &str) -> Vec<String> {
    // Both row-header cells and normal cells carry dates on different versions of the page.
    let row = row.replace("<th", "<td").replace("</th>", "</td>");
    elements(&row, "td").map(plain_text).collect()
}

fn plain_text(html: &str) -> String {
    let mut text = String::new();
    let mut inside_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => {
                inside_tag = true;
                text.push(' ');
            }
            '>' => inside_tag = false,
            ch if !inside_tag => text.push(ch),
            _ => {}
        }
    }
    text.replace("&nbsp;", " ")
        .replace("&#160;", " ")
        .replace("&#xA0;", " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn date(text: &str, year: i32) -> Option<NaiveDate> {
    let months = [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    let words: Vec<_> = text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    words.windows(2).find_map(|pair| {
        let day = pair[0].parse::<u32>().ok()?;
        let month = months
            .iter()
            .position(|month| pair[1].eq_ignore_ascii_case(month))?
            + 1;
        NaiveDate::from_ymd_opt(year, month as u32, day)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_current_table_and_uses_the_first_student_day() {
        let html = "<table><caption>2026 Victorian school term dates</caption>
            <tr><th>Term 1</th><td>Tuesday 27 January (<strong>students start Wednesday 28 January</strong> in government schools)</td><td>Thursday 2 April</td></tr>
            <tr><th>Term 2</th><td>Monday 20 April</td><td>Friday 26 June</td></tr>
            <tr><th>Term 3</th><td>Monday 13 July</td><td>Friday 18 September</td></tr>
            <tr><th>Term 4</th><td>Monday 5 October</td><td>Friday 18 December</td></tr></table>";
        let dates = parse(html, 2026).unwrap();
        assert_eq!(dates[0], ("2026-01-28".into(), "2026-04-02".into()));
        assert_eq!(dates[3], ("2026-10-05".into(), "2026-12-18".into()));
        assert!(parse(html, 2027).is_err());
    }
}
pub const STATES:[(&str,&str);9]=[
("Victoria","https://www.vic.gov.au/school-term-dates-and-holidays-victoria"),
("Western Australia","https://www.education.wa.edu.au/future-term-dates"),
("Australian Capital Territory","https://www.act.gov.au/living-in-the-act/public-holidays-school-terms-and-daylight-saving"),
("New South Wales (Eastern)","https://education.nsw.gov.au/schooling/calendars/{year}"),
("Northern Territory","https://nt.gov.au/learning/primary-and-secondary-students/school-term-dates-in-nt"),
("South Australia","https://www.education.sa.gov.au/parents-and-families/term-dates-south-australian-state-schools"),
("Tasmania","https://www.decyp.tas.gov.au/learning/term-dates/"),
("Queensland","https://education.qld.gov.au/about/Pages/termDates.aspx"),
("New South Wales (Western)","https://education.nsw.gov.au/schooling/calendars/{year}"),
];
pub fn url(state: usize) -> String {
    STATES[state.min(8)]
        .1
        .replace("{year}", &Local::now().year().to_string())
}

fn regional(html: &str, year: i32, state: usize) -> io::Result<Dates> {
    let raw = plain_text(html).to_ascii_lowercase();
    let text = raw
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let fail = || {
        io::Error::other(format!(
            "Could not verify four school terms for {year}. Check the official calendar."
        ))
    };
    let y = year.to_string();
    let mut candidates = Vec::new();
    let mut sa_table = String::new();
    if state == 5 {
        for row in elements(html, "tr") {
            let cells = cells(row);
            if cells.len() == 5 && cells[0].trim() == y {
                for (i, cell) in cells.iter().skip(1).enumerate() {
                    sa_table.push_str(&format!(" term {} {} ", i + 1, cell.to_ascii_lowercase()));
                }
                break;
            }
        }
        if !sa_table.is_empty() {
            candidates.push(sa_table.as_str());
        }
    }
    if state == 3 || state == 8 {
        if !text.contains(&format!("{year} term dates")) {
            return Err(fail());
        }
        if let Some(part) = text
            .split("first to last days for students")
            .nth(if state == 8 { 2 } else { 1 })
        {
            candidates.push(part);
        }
    } else {
        for (pos, _) in text.match_indices(&y) {
            let tail = &text[pos + 4..];
            if let Some((before, _)) = tail.split_once("term 1 ") {
                if before.len() < 240
                    && !before.split_whitespace().any(|w| {
                        w.parse::<i32>()
                            .is_ok_and(|v| v > 2000 && v < 2100 && v != year)
                    })
                {
                    candidates.push(tail)
                }
            }
        }
    }
    for mut part in candidates {
        let mut ranges = Vec::new();
        for i in 1..=4 {
            let Some((prefix, tail)) = part.split_once(&format!("term {i} ")) else {
                break;
            };
            if prefix.len() > 450
                || (prefix.contains("term 1 ") && !prefix.contains("term 1 holiday"))
            {
                break;
            }
            let block = tail.split("term ").next().unwrap();
            if block.starts_with("holiday") {
                break;
            }
            let words: Vec<_> = block.split_whitespace().take(25).collect();
            let mut dates = words.windows(2).filter_map(|w| date(&w.join(" "), year));
            let Some(first) = dates.next() else { break };
            let Some(second) = dates.next() else { break };
            let (a, b) = if (state == 4 && block.starts_with("teachers"))
                || block.starts_with("new students")
            {
                let Some(end) = dates.next() else { break };
                (second, end)
            } else {
                (first, second)
            };
            if !(42..=100).contains(&(b - a).num_days())
                || a.month().abs_diff(1 + (i - 1) * 3) > 1
                || b.month().abs_diff(i * 3) > 1
                || ranges.last().is_some_and(|&(_, last)| last >= a)
            {
                break;
            }
            ranges.push((a, b));
            part = tail;
        }
        if ranges.len() == 4 {
            return Ok(std::array::from_fn(|i| {
                (ranges[i].0.to_string(), ranges[i].1.to_string())
            }));
        }
    }
    Err(fail())
}

#[cfg(test)]
mod regional_tests {
    use super::*;
    #[test]
    fn student_dates() {
        let rest="Term 2 26 April to 2 July Term 3 19 July to 24 September Term 4 11 October to 16 December";
        for (state, start, day) in [
            (1, "1 February", "01"),
            (
                2,
                "New students: 1 February Continuing students: 2 February",
                "02",
            ),
            (4, "Teachers 1 February Students 3 February", "03"),
            (5, "1 February", "01"),
            (6, "4 February", "04"),
            (7, "1 February", "01"),
        ] {
            let holiday = if state == 6 {
                "Term 1 Holiday 10 April to 25 April"
            } else {
                ""
            };
            let page =
                format!("2027 school term dates <p>Term 1 {start} to 9 April</p>{holiday} {rest}");
            assert_eq!(
                regional(&page, 2027, state).unwrap()[0].0,
                format!("2027-02-{day}")
            );
            assert!(regional(&page, 2028, state).is_err());
        }
        let page=format!("2027 term dates First to last days for students Term 1 3 February to 9 April {rest} First to last days for students Term 1 10 February to 9 April {rest}");
        assert_eq!(regional(&page, 2027, 3).unwrap()[0].0, "2027-02-03");
        assert_eq!(regional(&page, 2027, 8).unwrap()[0].0, "2027-02-10");
    }
}
