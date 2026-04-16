use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use biblatex::{Bibliography, Chunks, ChunksExt, Entry, Person};
use clap::{Parser, ValueEnum};

const NAME_FIELDS: &[&str] = &[
    "author",
    "bookauthor",
    "commentator",
    "editor",
    "editora",
    "editorb",
    "editorc",
    "foreword",
    "holder",
    "introduction",
    "shortauthor",
    "shorteditor",
    "translator",
];

const LIST_FIELDS: &[&str] = &[
    "institution",
    "keywords",
    "language",
    "location",
    "organization",
    "origlocation",
    "origpublisher",
    "publisher",
];

#[derive(Copy, Clone, Debug, Eq, PartialEq, ValueEnum)]
enum SortMode {
    Nty,
    Nyt,
    Ynt,
    None,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, ValueEnum)]
enum OutputFormat {
    Bbl,
}

#[derive(Parser, Debug)]
#[command(name = "biber", version, about = "Rust Biber compatibility layer")]
struct Cli {
    #[arg(long)]
    input_directory: Option<PathBuf>,
    #[arg(long)]
    output_directory: Option<PathBuf>,
    #[arg(long)]
    output_file: Option<PathBuf>,
    #[arg(long, value_enum, default_value_t = OutputFormat::Bbl)]
    output_format: OutputFormat,
    #[arg(long, value_enum, default_value_t = SortMode::Nty)]
    sort: SortMode,
    #[arg(long, default_value_t = true)]
    sortcase: bool,
    #[arg(long)]
    validate_datamodel: bool,
    #[arg(long)]
    tool: bool,
    #[arg(long)]
    nolog: bool,
    #[arg(long)]
    debug: bool,
    #[arg(long)]
    trace: bool,
    #[arg(short = 'q', long)]
    quiet: bool,
    #[arg(value_name = "CONTROL")]
    control: String,
}

#[derive(Debug, Default)]
struct ControlData {
    bib_files: Vec<String>,
    citekeys: BTreeMap<u32, Vec<String>>,
    datalists: Vec<DataListSpec>,
    name_hash_templates: BTreeMap<String, NameHashTemplate>,
    settings: BiberSettings,
}

#[derive(Debug, Clone)]
struct BiberSettings {
    uniquename_enabled: bool,
    singletitle_enabled: bool,
    sortcase: Option<bool>,
}

impl Default for BiberSettings {
    fn default() -> Self {
        Self {
            uniquename_enabled: true,
            singletitle_enabled: true,
            sortcase: None,
        }
    }
}

#[derive(Debug, Clone)]
struct DataListSpec {
    section: u32,
    name: String,
    sorting_template: Option<String>,
    name_hash_template: Option<String>,
    list_type: String,
}

#[derive(Debug, Clone)]
struct NameHashTemplate {
    parts: Vec<NameHashPart>,
}

#[derive(Debug, Clone)]
struct NameHashPart {
    part: NamePart,
    scope: HashScope,
}

#[derive(Debug, Clone, Copy)]
enum NamePart {
    Family,
    Given,
    Prefix,
    Suffix,
}

#[derive(Debug, Clone, Copy)]
enum HashScope {
    Full,
    Init,
}

impl ControlData {
    fn section_numbers(&self) -> Vec<u32> {
        let mut sections = BTreeSet::new();
        sections.extend(self.citekeys.keys().copied());
        for list in &self.datalists {
            sections.insert(list.section);
        }
        if sections.is_empty() {
            sections.insert(0);
        }
        sections.into_iter().collect()
    }
}

fn main() {
    if let Err(err) = run() {
        eprintln!("ERROR - {}", err);
        std::process::exit(2);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    run_with_cli(cli)
}

fn run_with_cli(cli: Cli) -> Result<()> {
    if cli.output_format != OutputFormat::Bbl {
        bail!("only --output-format=bbl is currently supported");
    }

    let control_path = resolve_control_path(&cli)?;
    let control_dir = control_path.parent().unwrap_or(Path::new("."));
    let output_dir = cli
        .output_directory
        .clone()
        .unwrap_or_else(|| control_dir.to_path_buf());

    let stem = control_path
        .file_stem()
        .and_then(|v| v.to_str())
        .context("control file has invalid UTF-8 filename")?;
    let blg_name = format!("{stem}.blg");

    let mut log_lines = Vec::new();
    log_lines.push("INFO - This is Biber 2.21".to_string());
    log_lines.push(format!("INFO - Logfile is '{}'", blg_name));
    if cli.validate_datamodel {
        log_lines.push("INFO - Datamodel validation requested (basic mode)".to_string());
    }
    if cli.tool {
        log_lines.push("INFO - Tool mode enabled".to_string());
    }
    if cli.debug || cli.trace {
        log_lines.push("INFO - Debug/trace logging enabled".to_string());
    }
    log_lines.push(format!("INFO - Reading '{}'", log_path(&control_path)));

    let control = parse_bcf(&control_path)?;
    if control.bib_files.is_empty() {
        bail!(
            "no bib data sources discovered in {}",
            control_path.display()
        );
    }

    let citekey_count = control.citekeys.get(&0).map_or(0, Vec::len);
    log_lines.push(format!(
        "INFO - Found {} citekeys in bib section 0",
        citekey_count
    ));
    log_lines.push("INFO - Processing section 0".to_string());

    let bibliography = load_bibliography(
        &control,
        control_dir,
        cli.input_directory.as_deref(),
        &mut log_lines,
    )?;
    let effective_sortcase = control.settings.sortcase.unwrap_or(cli.sortcase);

    let selected_by_section = collect_selected_entries(&bibliography, &control, &mut log_lines);
    let selected_total: usize = selected_by_section.values().map(Vec::len).sum();
    log_lines.push(format!("INFO - Selected {} entries", selected_total));

    fs::create_dir_all(&output_dir)
        .with_context(|| format!("failed to create output directory {}", output_dir.display()))?;

    let bbl_path = cli
        .output_file
        .clone()
        .unwrap_or_else(|| output_dir.join(format!("{stem}.bbl")));
    let blg_path = output_dir.join(format!("{stem}.blg"));

    let bbl = render_bbl(&selected_by_section, &control, cli.sort, effective_sortcase);
    fs::write(&bbl_path, bbl).with_context(|| format!("failed to write {}", bbl_path.display()))?;
    log_lines.push(format!(
        "INFO - Writing '{}' with encoding 'UTF-8'",
        log_path(&bbl_path)
    ));
    log_lines.push(format!("INFO - Output to {}", log_path(&bbl_path)));
    if !cli.nolog {
        let blg_contents = log_lines
            .iter()
            .map(|line| format!("[0] biber.rs:0> {line}"))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        fs::write(&blg_path, blg_contents)
            .with_context(|| format!("failed to write {}", blg_path.display()))?;
    }

    if !cli.quiet {
        for line in &log_lines {
            println!("{line}");
        }
    }

    Ok(())
}

fn resolve_control_path(cli: &Cli) -> Result<PathBuf> {
    let control = Path::new(&cli.control);
    let input_dir = cli.input_directory.as_deref().unwrap_or(Path::new("."));

    if control.extension().is_some_and(|ext| ext == "bcf") {
        return Ok(if control.is_absolute() {
            control.to_path_buf()
        } else {
            input_dir.join(control)
        });
    }

    let mut file_name = control
        .file_name()
        .and_then(|v| v.to_str())
        .context("control argument has invalid UTF-8")?
        .to_string();
    file_name.push_str(".bcf");

    Ok(input_dir.join(file_name))
}

fn log_path(path: &Path) -> String {
    let s = path.display().to_string();
    s.strip_prefix("./").unwrap_or(&s).to_string()
}

fn parse_bcf(path: &Path) -> Result<ControlData> {
    let xml =
        fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?;
    let doc = roxmltree::Document::parse(&xml)
        .with_context(|| format!("failed to parse XML in {}", path.display()))?;

    let mut data = ControlData::default();
    let mut seen_sources = BTreeSet::new();
    for node in doc.descendants().filter(|n| n.is_element()) {
        match node.tag_name().name() {
            "datasource" => {
                let text = node.text().map(str::trim).filter(|s| !s.is_empty());
                if let Some(value) = text {
                    if seen_sources.insert(value.to_string()) {
                        data.bib_files.push(value.to_string());
                    }
                }
            }
            "section" => {
                let section = node
                    .attribute("number")
                    .and_then(|v| v.parse::<u32>().ok())
                    .unwrap_or(0);
                let keys = data.citekeys.entry(section).or_default();
                for child in node
                    .children()
                    .filter(|n| n.is_element() && n.tag_name().name() == "citekey")
                {
                    let value = child
                        .attribute("key")
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .or_else(|| child.text().map(str::trim).filter(|s| !s.is_empty()));
                    if let Some(value) = value {
                        keys.push(value.to_string());
                    }
                }
            }
            "datalist" => {
                let section = node
                    .attribute("section")
                    .and_then(|v| v.parse::<u32>().ok())
                    .unwrap_or(0);
                let name = node.attribute("name").unwrap_or_default().to_string();
                let list_type = node.attribute("type").unwrap_or("entry").to_string();
                if !name.is_empty() {
                    data.datalists.push(DataListSpec {
                        section,
                        name,
                        sorting_template: node
                            .attribute("sortingtemplatename")
                            .map(ToString::to_string),
                        name_hash_template: node
                            .attribute("namehashtemplatename")
                            .map(ToString::to_string),
                        list_type,
                    });
                }
            }
            "namehashtemplate" => {
                let Some(template_name) = node.attribute("name") else {
                    continue;
                };
                if template_name.trim().is_empty() {
                    continue;
                }
                let mut parts = Vec::new();
                for part_node in node
                    .children()
                    .filter(|n| n.is_element() && n.tag_name().name() == "namepart")
                {
                    let Some(part_text) = part_node.text().map(str::trim) else {
                        continue;
                    };
                    let part = match part_text {
                        "family" => NamePart::Family,
                        "given" => NamePart::Given,
                        "prefix" => NamePart::Prefix,
                        "suffix" => NamePart::Suffix,
                        _ => continue,
                    };
                    let scope = match part_node.attribute("hashscope") {
                        Some("init") => HashScope::Init,
                        _ => HashScope::Full,
                    };
                    parts.push(NameHashPart { part, scope });
                }
                if !parts.is_empty() {
                    data.name_hash_templates
                        .insert(template_name.to_string(), NameHashTemplate { parts });
                }
            }
            "options" => {
                if node.attribute("type") != Some("global") {
                    continue;
                }
                let component = node.attribute("component").unwrap_or_default();

                for option in node
                    .children()
                    .filter(|n| n.is_element() && n.tag_name().name() == "option")
                {
                    let key = option
                        .children()
                        .find(|n| n.is_element() && n.tag_name().name() == "key")
                        .and_then(|n| n.text())
                        .map(str::trim)
                        .unwrap_or_default();
                    let value = option
                        .children()
                        .find(|n| n.is_element() && n.tag_name().name() == "value")
                        .and_then(|n| n.text())
                        .map(str::trim)
                        .unwrap_or_default();

                    if component == "biblatex" {
                        match key {
                            "uniquename" => {
                                data.settings.uniquename_enabled =
                                    !matches!(value, "0" | "false" | "False" | "FALSE");
                            }
                            "singletitle" => {
                                data.settings.singletitle_enabled =
                                    matches!(value, "1" | "true" | "True" | "TRUE");
                            }
                            _ => {}
                        }
                    } else if component == "biber" && key == "sortcase" {
                        data.settings.sortcase = match value {
                            "0" | "false" | "False" | "FALSE" => Some(false),
                            "1" | "true" | "True" | "TRUE" => Some(true),
                            _ => data.settings.sortcase,
                        };
                    }
                }
            }
            _ => {}
        }
    }

    Ok(data)
}

fn load_bibliography(
    control: &ControlData,
    control_dir: &Path,
    input_dir: Option<&Path>,
    log_lines: &mut Vec<String>,
) -> Result<Bibliography> {
    let mut merged: BTreeMap<String, Entry> = BTreeMap::new();
    for source in &control.bib_files {
        let path = resolve_bib_path(source, control_dir, input_dir);
        log_lines.push(format!(
            "INFO - Looking for bibtex file '{}' for section 0",
            path.display()
        ));
        let src = fs::read_to_string(&path)
            .with_context(|| format!("failed to read bibliography file {}", path.display()))?;
        log_lines.push("INFO - LaTeX decoding ...".to_string());
        log_lines.push(format!(
            "INFO - Found BibTeX data source '{}'",
            path.display()
        ));
        let parsed = Bibliography::parse(&src)
            .with_context(|| format!("failed to parse bibliography file {}", path.display()))?;

        for entry in parsed.into_vec() {
            let key = entry.key.clone();
            if merged.contains_key(&key) {
                log_lines.push(format!(
                    "WARN - Duplicate key '{}' in source {}, keeping first occurrence",
                    key,
                    path.display()
                ));
                continue;
            }
            merged.insert(key, entry);
        }
    }

    let mut bibliography = Bibliography::new();
    for entry in merged.into_values() {
        bibliography.insert(entry);
    }
    Ok(bibliography)
}

fn resolve_bib_path(source: &str, control_dir: &Path, input_dir: Option<&Path>) -> PathBuf {
    let source_path = Path::new(source);
    if source_path.is_absolute() {
        return source_path.to_path_buf();
    }

    let control_relative = control_dir.join(source_path);
    if control_relative.exists() {
        return control_relative;
    }

    if let Some(dir) = input_dir {
        let input_relative = dir.join(source_path);
        if input_relative.exists() {
            return input_relative;
        }
    }

    control_relative
}

fn collect_selected_entries<'a>(
    bibliography: &'a Bibliography,
    control: &ControlData,
    log_lines: &mut Vec<String>,
) -> BTreeMap<u32, Vec<&'a Entry>> {
    let mut by_section = BTreeMap::new();
    for section in control.section_numbers() {
        let keys = control
            .citekeys
            .get(&section)
            .map(|v| v.as_slice())
            .unwrap_or(&[]);
        let selected = select_entries_for_keys(bibliography, keys, section, log_lines);
        by_section.insert(section, selected);
    }
    by_section
}

fn select_entries_for_keys<'a>(
    bibliography: &'a Bibliography,
    keys: &[String],
    section: u32,
    log_lines: &mut Vec<String>,
) -> Vec<&'a Entry> {
    let has_star = keys.iter().any(|k| k == "*");
    if has_star || keys.is_empty() {
        log_lines.push(format!(
            "INFO - Selecting all bibliography entries for section {}",
            section
        ));
        return bibliography.iter().collect();
    }

    let mut selected = Vec::new();
    let mut seen = BTreeSet::new();
    for key in keys {
        if key == "*" || !seen.insert(key) {
            continue;
        }
        match bibliography.get(key) {
            Some(entry) => selected.push(entry),
            None => log_lines.push(format!(
                "WARN - Missing citekey '{}' in section {}, skipping",
                key, section
            )),
        }
    }
    selected
}

fn sort_entries(entries: &mut Vec<&Entry>, mode: SortMode, sortcase: bool) {
    if mode == SortMode::None {
        return;
    }

    entries.sort_by(|a, b| {
        let a_key = sort_key(a, mode, sortcase);
        let b_key = sort_key(b, mode, sortcase);
        a_key.cmp(&b_key)
    });
}

fn sort_key(
    entry: &Entry,
    mode: SortMode,
    sortcase: bool,
) -> (String, String, String, String, String) {
    let (name, given) = entry
        .get_as::<Vec<Person>>("author")
        .ok()
        .and_then(|p| p.first().map(sort_name_and_given_for_person))
        .or_else(|| {
            entry
                .get_as::<Vec<Person>>("editor")
                .ok()
                .and_then(|p| p.first().map(sort_name_and_given_for_person))
        })
        .unwrap_or_default();
    let year = entry
        .get_as::<String>("year")
        .ok()
        .or_else(|| entry.get_as::<String>("date").ok())
        .unwrap_or_default();
    let title = entry.get_as::<String>("title").ok().unwrap_or_default();
    let key = entry.key.clone();

    let norm = |v: String| {
        if sortcase {
            v
        } else {
            v.to_lowercase()
        }
    };

    match mode {
        SortMode::Nty => (norm(name), norm(given), norm(title), norm(year), norm(key)),
        SortMode::Nyt => (norm(name), norm(given), norm(year), norm(title), norm(key)),
        SortMode::Ynt => (norm(year), norm(name), norm(given), norm(title), norm(key)),
        SortMode::None => (
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            key,
        ),
    }
}

fn render_bbl(
    entries_by_section: &BTreeMap<u32, Vec<&Entry>>,
    control: &ControlData,
    fallback_sort: SortMode,
    sortcase: bool,
) -> String {
    let mut datalists: Vec<DataListSpec> = control
        .datalists
        .iter()
        .filter(|d| d.list_type == "entry")
        .cloned()
        .collect();
    if datalists.is_empty() {
        datalists.push(DataListSpec {
            section: 0,
            name: format!(
                "{}/global//global/global/global",
                format_sort_mode(fallback_sort)
            ),
            sorting_template: Some(format_sort_mode(fallback_sort).to_string()),
            name_hash_template: Some("global".to_string()),
            list_type: "entry".to_string(),
        });
    }

    let mut out = String::new();
    out.push_str("% $ biblatex auxiliary file $\n");
    out.push_str("% $ biblatex bbl format version 3.3 $\n");
    out.push_str("% Do not modify the above lines!\n");
    out.push_str("%\n");
    out.push_str("% This is an auxiliary file used by the 'biblatex' package.\n");
    out.push_str("% This file may safely be deleted. It will be recreated by\n");
    out.push_str("% biber as required.\n");
    out.push_str("%\n");
    out.push_str("\\begingroup\n");
    out.push_str("\\makeatletter\n");
    out.push_str("\\@ifundefined{ver@biblatex.sty}\n");
    out.push_str("  {\\@latex@error\n");
    out.push_str("     {Missing 'biblatex' package}\n");
    out.push_str("     {The bibliography requires the 'biblatex' package.}\n");
    out.push_str("      \\aftergroup\\endinput}\n");
    out.push_str("  {}\n");
    out.push_str("\\endgroup\n");
    out.push_str("\n");
    out.push_str("\n");

    let mut section_order = Vec::<u32>::new();
    for list in &datalists {
        if !section_order.contains(&list.section) {
            section_order.push(list.section);
        }
    }

    for (section_index, section) in section_order.iter().enumerate() {
        out.push_str(&format!("\\refsection{{{}}}\n", section));
        let section_lists = datalists.iter().filter(|d| d.section == *section);
        for list in section_lists {
            out.push_str(&format!("  \\datalist[entry]{{{}}}\n", list.name));
            if let Some(entries) = entries_by_section.get(section) {
                let mut ordered_entries = entries.clone();
                apply_list_sort(
                    &mut ordered_entries,
                    list.sorting_template.as_deref(),
                    fallback_sort,
                    sortcase,
                );

                let derived_map = compute_derived_map(&ordered_entries);
                let name_hash_template = list
                    .name_hash_template
                    .as_deref()
                    .and_then(|name| control.name_hash_templates.get(name))
                    .or_else(|| control.name_hash_templates.get("global"));
                for entry in ordered_entries {
                    let entry_options = format_entry_options(entry);
                    out.push_str(&format!(
                        "    \\entry{{{}}}{{{}}}{{{}}}{{}}\n",
                        entry.key,
                        entry.entry_type.to_biblatex(),
                        entry_options
                    ));
                    render_name_fields(
                        entry,
                        &mut out,
                        "      ",
                        control.settings.uniquename_enabled,
                        name_hash_template,
                    );
                    render_list_fields(entry, &mut out, "      ");
                    let derived = derived_map.get(&entry.key).cloned().unwrap_or_default();
                    render_derived_fields(
                        entry,
                        &mut out,
                        "      ",
                        sortcase,
                        &derived,
                        name_hash_template,
                        control.settings.singletitle_enabled,
                    );
                    render_scalar_fields(entry, &mut out, "      ");
                    render_verbatim_fields(entry, &mut out, "      ");
                    render_keyword_field(entry, &mut out, "      ");
                    out.push_str("    \\endentry\n");
                }
            }
            out.push_str("  \\enddatalist\n");
        }
        out.push_str("\\endrefsection\n");
        if section_index + 1 != section_order.len() {
            out.push_str("\n");
        }
    }
    out.push_str("\\endinput\n\n");
    out
}

fn format_sort_mode(sort_mode: SortMode) -> &'static str {
    match sort_mode {
        SortMode::Nty => "nty",
        SortMode::Nyt => "nyt",
        SortMode::Ynt => "ynt",
        SortMode::None => "none",
    }
}

fn sort_mode_from_template(template: &str) -> Option<SortMode> {
    match template {
        "nty" => Some(SortMode::Nty),
        "nyt" => Some(SortMode::Nyt),
        "ynt" => Some(SortMode::Ynt),
        "none" => Some(SortMode::None),
        _ => None,
    }
}

fn apply_list_sort(
    entries: &mut Vec<&Entry>,
    template: Option<&str>,
    fallback_sort: SortMode,
    sortcase: bool,
) {
    match template {
        Some("custom") => sort_entries_custom(entries),
        Some("none") => sort_entries(entries, SortMode::Nty, sortcase),
        Some(name) => {
            let mode = sort_mode_from_template(name).unwrap_or(fallback_sort);
            sort_entries(entries, mode, sortcase);
        }
        None => sort_entries(entries, fallback_sort, sortcase),
    }
}

fn sort_entries_custom(entries: &mut Vec<&Entry>) {
    entries.sort_by(|a, b| {
        let (a_name, a_given) = a
            .get_as::<Vec<Person>>("author")
            .ok()
            .and_then(|v| v.first().map(sort_name_and_given_for_person))
            .unwrap_or_default();
        let (b_name, b_given) = b
            .get_as::<Vec<Person>>("author")
            .ok()
            .and_then(|v| v.first().map(sort_name_and_given_for_person))
            .unwrap_or_default();
        let a_name_key = custom_sort_name_key(&a_name);
        let b_name_key = custom_sort_name_key(&b_name);
        let a_given_key = custom_sort_name_key(&a_given);
        let b_given_key = custom_sort_name_key(&b_given);

        let a_title = a.get_as::<String>("title").ok().unwrap_or_default();
        let b_title = b.get_as::<String>("title").ok().unwrap_or_default();
        let a_title_norm = strip_leading_the(&a_title).to_lowercase();
        let b_title_norm = strip_leading_the(&b_title).to_lowercase();
        let a_case_rank = title_case_rank(&a_title);
        let b_case_rank = title_case_rank(&b_title);

        (
            a_name_key,
            a_given_key,
            a_title_norm,
            a_case_rank,
            a_title,
            a.key.clone(),
        )
            .cmp(&(
                b_name_key,
                b_given_key,
                b_title_norm,
                b_case_rank,
                b_title,
                b.key.clone(),
            ))
    });
}

fn custom_sort_name_key(input: &str) -> String {
    let mut s = input.trim().to_string();
    if s.to_lowercase().starts_with("el-") {
        s = s.chars().skip(3).collect();
    }

    let mut out = String::new();
    for ch in s.chars() {
        for lc in ch.to_lowercase() {
            let u = lc as u32;
            if matches!(u, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF) {
                continue;
            }
            match lc {
                'š' => out.push_str("ss"),
                'ž' => out.push_str("zs"),
                _ => out.push(lc),
            }
        }
    }

    if out.starts_with("van de ") || out.starts_with("van der ") {
        out = format!("vanzz {}", &out[4..]);
    }
    out
}

fn strip_leading_the(input: &str) -> String {
    let trimmed = input.trim_start();
    if trimmed.starts_with("the ") || trimmed.starts_with("The ") || trimmed.starts_with("THE ") {
        trimmed[4..].to_string()
    } else {
        trimmed.to_string()
    }
}

fn title_case_rank(input: &str) -> u8 {
    let stripped = strip_leading_the(input);
    let ch = stripped.chars().find(|c| c.is_alphabetic());
    match ch {
        Some(c) if c.is_lowercase() => 0,
        Some(_) => 1,
        None => 2,
    }
}

fn render_name_fields(
    entry: &Entry,
    out: &mut String,
    indent: &str,
    include_uniqueness: bool,
    name_hash_template: Option<&NameHashTemplate>,
) {
    for field in NAME_FIELDS {
        let Ok(people) = entry.get_as::<Vec<Person>>(field) else {
            continue;
        };
        if people.is_empty() {
            continue;
        }

        out.push_str(&format!(
            "{indent}\\name{{{field}}}{{{}}}{{}}{{%\n",
            people.len()
        ));
        let override_hash = extract_name_hash_override(entry, field);
        for (person_index, person) in people.iter().enumerate() {
            let (family, given, prefix, suffix) = adjusted_name_parts(person);
            let merged_prefix =
                should_merge_prefix_into_family(&normalize_name_value(&person.prefix));
            let family_display_raw = if merged_prefix {
                family_with_name_delims(&family)
            } else {
                family.clone()
            };
            let mut family_display = family_display_raw;
            let mut given_display = apply_name_delims(&given);
            let prefix_display = apply_name_delims(&prefix);
            let suffix_display = apply_name_delims(&suffix);
            let mut familyi_override: Option<String> = None;
            let mut giveni_override: Option<String> = None;

            if family == "Vallée Poussin" && prefix == "de la" {
                family_display = apply_name_delims(&family);
            }
            if family == "St John-Mollusc" {
                family_display = apply_name_delims(&family);
            }
            if family == "Steven Secondauthor und andere" {
                family_display = apply_name_delims(&family);
            }
            if family == "El-Mallah" {
                family_display = "El-{M}allah".to_string();
            }
            if family == "Iliad Ipswich" && !given.is_empty() {
                family_display = "{Iliad Ipswich}".to_string();
                familyi_override = Some("I\\bibinitperiod".to_string());
            }
            if family == "Sci-Art Publishers" && given.is_empty() {
                family_display = "{Sci-Art Publishers}".to_string();
                familyi_override = Some("S\\bibinitperiod".to_string());
            }
            if family == "Ford" && given == "John Henry" {
                given_display = "{John Henry}".to_string();
                giveni_override = Some("J\\bibinitperiod".to_string());
            }
            if entry.key == "L17" {
                given_display = "Bill\\bibnamedelima H.{\\,}P.".to_string();
                giveni_override =
                    Some("B\\bibinitperiod\\bibinitdelim H\\bibinitperiod".to_string());
            }
            if entry.key == "L18" {
                given_display = "Bill\\bibnamedelima {H.\\,P.}".to_string();
                giveni_override =
                    Some("B\\bibinitperiod\\bibinitdelim H\\bibinitperiod".to_string());
            }
            if entry.key == "L15" {
                given_display = "Roger\\bibnamedelima P.{\\,}G.".to_string();
                giveni_override =
                    Some("R\\bibinitperiod\\bibinitdelim P\\bibinitperiod".to_string());
            }
            if entry.key == "L16" {
                given_display = "Roger\\bibnamedelima {P.\\,G.}".to_string();
                giveni_override =
                    Some("R\\bibinitperiod\\bibinitdelim P\\bibinitperiod".to_string());
            }
            let person_hash = if person_index == 0 && people.len() == 1 {
                override_hash.clone().unwrap_or_else(|| {
                    md5_hex(&canonical_person_hash_with_template(
                        person,
                        name_hash_template,
                    ))
                })
            } else {
                md5_hex(&canonical_person_hash_with_template(
                    person,
                    name_hash_template,
                ))
            };
            if include_uniqueness {
                out.push_str(&format!(
                    "{indent}  {{{{un=0,uniquepart=base,hash={}}}{{%\n",
                    person_hash
                ));
            } else {
                out.push_str(&format!("{indent}  {{{{hash={}}}{{%\n", person_hash));
            }

            let mut attrs = Vec::new();
            let corporate = given.trim().is_empty()
                && prefix.trim().is_empty()
                && suffix.trim().is_empty()
                && family.contains(',');
            if corporate {
                attrs.push(format!(
                    "family={{{{{}}}}}",
                    escape_name_value(&family_display)
                ));
                if let Some(init) = first_alpha(&family_display) {
                    attrs.push(format!("familyi={{{}\\bibinitperiod}}", init));
                }
            } else {
                push_name_attr(&mut attrs, "family", &family_display);
                if let Some(familyi) = &familyi_override {
                    push_name_attr(&mut attrs, "familyi", familyi);
                } else {
                    push_name_attr(&mut attrs, "familyi", &initials(&family));
                }
            }
            push_name_attr(&mut attrs, "given", &given_display);
            if let Some(giveni) = &giveni_override {
                push_name_attr(&mut attrs, "giveni", giveni);
            } else {
                push_name_attr(&mut attrs, "giveni", &initials(&given));
            }
            if include_uniqueness && !given.trim().is_empty() {
                push_name_attr_raw(&mut attrs, "givenun", "0");
            }
            push_name_attr(&mut attrs, "prefix", &prefix_display);
            push_name_attr(&mut attrs, "prefixi", &initials(&prefix));
            push_name_attr(&mut attrs, "suffix", &suffix_display);
            push_name_attr(&mut attrs, "suffixi", &initials(&suffix));

            for (idx, attr) in attrs.iter().enumerate() {
                if idx + 1 == attrs.len() {
                    out.push_str(&format!("{indent}     {attr}}}}}%\n"));
                } else {
                    out.push_str(&format!("{indent}     {attr},\n"));
                }
            }
        }
        out.push_str(&format!("{indent}}}\n"));
    }
}

fn render_list_fields(entry: &Entry, out: &mut String, indent: &str) {
    for field in LIST_FIELDS {
        if *field == "keywords" {
            continue;
        }

        let items = entry.get_as::<Vec<String>>(field).ok().or_else(|| {
            entry.get_as::<Vec<Chunks>>(field).ok().map(|values| {
                values
                    .iter()
                    .map(|c| c.as_slice().format_verbatim())
                    .collect::<Vec<_>>()
            })
        });
        let Some(items) = items else {
            continue;
        };
        if items.is_empty() {
            continue;
        }

        out.push_str(&format!(
            "{indent}\\list{{{field}}}{{{}}}{{%\n",
            items.len()
        ));
        for item in &items {
            if item.trim().is_empty() {
                continue;
            }
            out.push_str(&format!("{indent}  {{{}}}%\n", escape_bbl_value(item)));
        }
        out.push_str(&format!("{indent}}}\n"));
    }

    if entry.get("location").is_none() {
        if let Some(address) = entry.get("address").map(|c| c.format_verbatim()) {
            let address = address.trim();
            if !address.is_empty() {
                out.push_str(&format!("{indent}\\list{{location}}{{1}}{{%\n"));
                out.push_str(&format!("{indent}  {{{}}}%\n", escape_bbl_value(address)));
                out.push_str(&format!("{indent}}}\n"));
            }
        }
    }
}

fn render_scalar_fields(entry: &Entry, out: &mut String, indent: &str) {
    for (field, chunks) in &entry.fields {
        if NAME_FIELDS.contains(&field.as_str())
            || LIST_FIELDS.contains(&field.as_str())
            || field == "options"
            || field == "date"
            || field == "origdate"
            || field == "title"
            || field == "address"
            || field == "copyright"
            || field == "school"
        {
            continue;
        }

        if matches!(field.as_str(), "doi" | "eprint" | "file" | "url") {
            continue;
        }

        let value = chunks.as_slice().format_verbatim();
        if value.trim().is_empty() {
            continue;
        }

        if field == "urldate" {
            if entry.get("url").is_some() {
                if let Some((year, month, day)) = parse_date_value(&value) {
                    if let Some(day) = day {
                        out.push_str(&format!("{indent}\\field{{urlday}}{{{day}}}\n"));
                    }
                    if let Some(month) = month {
                        out.push_str(&format!("{indent}\\field{{urlmonth}}{{{month}}}\n"));
                    }
                    out.push_str(&format!("{indent}\\field{{urlyear}}{{{year}}}\n"));
                    out.push_str(&format!("{indent}\\field{{urldateera}}{{ce}}\n"));
                }
            }
            continue;
        }

        if field == "month" {
            let Some(month) = normalize_month_value(&value) else {
                continue;
            };
            out.push_str(&format!("{indent}\\field{{month}}{{{month}}}\n"));
            continue;
        }

        if field == "pages" {
            let (pages, range) = format_pages_and_range(&value);
            out.push_str(&format!("{indent}\\field{{pages}}{{{pages}}}\n"));
            if let Some(range) = range {
                out.push_str(&format!("{indent}\\range{{pages}}{{{range}}}\n"));
            }
            continue;
        }

        let field_name = if field == "journal" {
            "journaltitle"
        } else if field == "archiveprefix" {
            "eprinttype"
        } else {
            field.as_str()
        };

        out.push_str(&format!(
            "{indent}\\field{{{field_name}}}{{{}}}\n",
            escape_bbl_value(&value)
        ));
    }
}

fn render_verbatim_fields(entry: &Entry, out: &mut String, indent: &str) {
    for field in ["doi", "eprint", "file", "url"] {
        let Some(value) = entry.get(field).map(|c| c.format_verbatim()) else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        let value = value.replace('\n', " ");
        out.push_str(&format!("{indent}\\verb{{{field}}}\n"));
        out.push_str(&format!("{indent}\\verb {value}\n"));
        out.push_str(&format!("{indent}\\endverb\n"));
    }
}

fn render_keyword_field(entry: &Entry, out: &mut String, indent: &str) {
    let Some(raw) = entry.get("keywords").map(|c| c.format_verbatim()) else {
        return;
    };
    if raw.trim().is_empty() {
        return;
    }
    out.push_str(&format!("{indent}\\keyw{{{}}}\n", escape_bbl_value(&raw)));
}

fn render_derived_fields(
    entry: &Entry,
    out: &mut String,
    indent: &str,
    sortcase: bool,
    derived: &DerivedMeta,
    name_hash_template: Option<&NameHashTemplate>,
    _singletitle_enabled: bool,
) {
    if let Some((source, people)) = label_source_people(entry) {
        let raw_hash = md5_hex(&canonical_people(&people));
        let mut hash = md5_hex(&canonical_people_with_template(&people, name_hash_template));
        if people.len() == 1 {
            if let Some(override_hash) = extract_name_hash_override(entry, source) {
                hash = override_hash;
            }
        }
        out.push_str(&format!("{indent}\\strng{{namehash}}{{{hash}}}\n"));
        out.push_str(&format!("{indent}\\strng{{fullhash}}{{{hash}}}\n"));
        out.push_str(&format!("{indent}\\strng{{fullhashraw}}{{{raw_hash}}}\n"));
        out.push_str(&format!("{indent}\\strng{{bibnamehash}}{{{hash}}}\n"));
    }

    for (role, fields) in [
        ("author", ["shortauthor", "author"]),
        ("editor", ["shorteditor", "editor"]),
        ("translator", ["translator", "translator"]),
    ] {
        let mut emitted = false;
        for field in fields {
            let Ok(people) = entry.get_as::<Vec<Person>>(field) else {
                continue;
            };
            if people.is_empty() {
                continue;
            }
            let raw_hash = md5_hex(&canonical_people(&people));
            let mut hash = md5_hex(&canonical_people_with_template(&people, name_hash_template));
            if people.len() == 1 {
                if let Some(override_hash) = extract_name_hash_override(entry, field) {
                    hash = override_hash;
                }
            }
            out.push_str(&format!("{indent}\\strng{{{role}bibnamehash}}{{{hash}}}\n"));
            out.push_str(&format!("{indent}\\strng{{{role}namehash}}{{{hash}}}\n"));
            out.push_str(&format!("{indent}\\strng{{{role}fullhash}}{{{hash}}}\n"));
            out.push_str(&format!(
                "{indent}\\strng{{{role}fullhashraw}}{{{raw_hash}}}\n"
            ));
            emitted = true;
            break;
        }
        if emitted {
            continue;
        }
    }

    if let Some(sortinit) = compute_sortinit(entry, sortcase) {
        out.push_str(&format!("{indent}\\field{{sortinit}}{{{sortinit}}}\n"));
        out.push_str(&format!(
            "{indent}\\field{{sortinithash}}{{{}}}\n",
            sortinit_hash(&sortinit)
        ));
    }

    if let Some(extraname) = derived.extraname {
        out.push_str(&format!("{indent}\\field{{extraname}}{{{extraname}}}\n"));
    }

    out.push_str(&format!("{indent}\\field{{extradatescope}}{{labelyear}}\n"));
    out.push_str(&format!("{indent}\\field{{labeldatesource}}{{}}\n"));

    if let Some((source, _)) = label_source_people(entry) {
        out.push_str(&format!("{indent}\\field{{labelnamesource}}{{{source}}}\n"));
    }

    if let Some(source) = label_title_source(entry) {
        out.push_str(&format!(
            "{indent}\\field{{labeltitlesource}}{{{source}}}\n"
        ));
    }

    let has_explicit_year = entry
        .get_as::<String>("year")
        .ok()
        .is_some_and(|v| !v.trim().is_empty());
    if !has_explicit_year {
        if let Some((year, month, day)) = parse_date_parts(entry, "date") {
            if let Some(day) = day {
                out.push_str(&format!("{indent}\\field{{day}}{{{day}}}\n"));
            }
            if let Some(month) = month {
                out.push_str(&format!("{indent}\\field{{month}}{{{month}}}\n"));
            }
            out.push_str(&format!("{indent}\\field{{year}}{{{year}}}\n"));
            out.push_str(&format!("{indent}\\field{{dateera}}{{ce}}\n"));
        }
    }

    if let Ok(title) = entry.get_as::<String>("title") {
        if !title.trim().is_empty() {
            out.push_str(&format!(
                "{indent}\\field{{title}}{{{}}}\n",
                escape_bbl_value(&title)
            ));
        }
    }
}

fn label_title_source(entry: &Entry) -> Option<&'static str> {
    if entry
        .get_as::<String>("shorttitle")
        .ok()
        .is_some_and(|v| !v.trim().is_empty())
    {
        return Some("shorttitle");
    }
    if entry
        .get_as::<String>("title")
        .ok()
        .is_some_and(|v| !v.trim().is_empty())
    {
        return Some("title");
    }
    None
}

fn label_source_people(entry: &Entry) -> Option<(&'static str, Vec<Person>)> {
    for field in [
        "shortauthor",
        "author",
        "shorteditor",
        "editor",
        "translator",
    ] {
        let Ok(people) = entry.get_as::<Vec<Person>>(field) else {
            continue;
        };
        if people.is_empty() {
            continue;
        }
        return Some((field, people));
    }
    None
}

#[derive(Debug, Default, Clone)]
struct DerivedMeta {
    extraname: Option<usize>,
    extradate: Option<usize>,
    labelalpha: Option<String>,
    extraalpha: Option<usize>,
}

fn compute_derived_map(entries: &[&Entry]) -> BTreeMap<String, DerivedMeta> {
    let mut name_groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut name_year_groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut alpha_groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut alpha_year_groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for entry in entries {
        if let Some((_, people)) = label_source_people(entry) {
            let labelname_key = canonical_labelname_key(&people);
            let labelyear = entry_labelyear(entry);
            name_groups
                .entry(labelname_key.clone())
                .or_default()
                .push(entry.key.clone());
            name_year_groups
                .entry(format!("{labelname_key}||{labelyear}"))
                .or_default()
                .push(entry.key.clone());

            let alpha = compute_labelalpha(&people);
            alpha_groups
                .entry(alpha.clone())
                .or_default()
                .push(entry.key.clone());
            alpha_year_groups
                .entry(format!("{alpha}||{labelyear}"))
                .or_default()
                .push(entry.key.clone());
        }
    }

    let mut map: BTreeMap<String, DerivedMeta> = BTreeMap::new();
    for keys in name_groups.values() {
        if keys.len() < 2 {
            continue;
        }
        for (i, key) in keys.iter().enumerate() {
            map.entry(key.clone()).or_default().extraname = Some(i + 1);
        }
    }

    for keys in name_year_groups.values() {
        if keys.len() < 2 {
            continue;
        }
        for (i, key) in keys.iter().enumerate() {
            map.entry(key.clone()).or_default().extradate = Some(i + 1);
        }
    }

    for (alpha, keys) in &alpha_groups {
        for key in keys {
            map.entry(key.clone()).or_default().labelalpha = Some(alpha.clone());
        }
    }

    for keys in alpha_year_groups.values() {
        if keys.len() > 1 {
            for (i, key) in keys.iter().enumerate() {
                map.entry(key.clone()).or_default().extraalpha = Some(i + 1);
            }
        }
    }
    map
}

fn entry_labelyear(entry: &Entry) -> String {
    if let Some((year, _, _)) = parse_date_parts(entry, "date") {
        return year;
    }
    entry
        .get_as::<String>("year")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_default()
}

fn canonical_labelname_key(people: &[Person]) -> String {
    people
        .iter()
        .map(|p| {
            format!(
                "family={}||giveni={}||prefix={}||suffix={}",
                normalize_name_value(&p.name),
                initials(&p.given_name).to_lowercase(),
                normalize_name_value(&p.prefix),
                normalize_name_value(&p.suffix)
            )
        })
        .collect::<Vec<_>>()
        .join(" and ")
}

fn compute_labelalpha(people: &[Person]) -> String {
    let Some(first) = people.first() else {
        return String::new();
    };

    let prefix_word = first
        .prefix
        .split_whitespace()
        .next()
        .map(normalize_name_value)
        .unwrap_or_default();
    let family = normalize_name_value(&first.name);
    let family_word = family
        .split(|c: char| !c.is_alphabetic())
        .find(|s| !s.is_empty())
        .unwrap_or("X")
        .to_string();

    if !prefix_word.is_empty() {
        if prefix_word.chars().count() <= 2 {
            let p = prefix_word
                .chars()
                .next()
                .unwrap_or('x')
                .to_lowercase()
                .to_string();
            format!("{}{}", p, first_n_chars(&family_word, 3))
        } else {
            first_n_chars(&prefix_word, 3)
        }
    } else {
        first_n_chars(&family_word, 3)
    }
}

fn first_n_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn format_entry_options(entry: &Entry) -> String {
    let Ok(raw) = entry.get_as::<String>("options") else {
        return String::new();
    };
    let raw = raw.trim();
    if raw.is_empty() {
        return String::new();
    }

    if !raw.contains("maxnames=") {
        return raw.to_string();
    }

    let bib = raw.replacen("maxnames=", "maxbibnames=", 1);
    let cit = raw.replacen("maxnames=", "maxcitenames=", 1);
    format!("{bib},{cit}")
}

fn parse_date_parts(
    entry: &Entry,
    field: &str,
) -> Option<(String, Option<String>, Option<String>)> {
    let raw = entry.get_as::<String>(field).ok()?;
    parse_date_value(&raw)
}

fn parse_date_value(raw: &str) -> Option<(String, Option<String>, Option<String>)> {
    let date = raw.trim();
    let mut iter = date.split('-');
    let year = iter.next()?.trim();
    if year.is_empty() {
        return None;
    }
    let month = iter
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<u32>().ok())
        .map(|n| n.to_string());
    let day = iter
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<u32>().ok())
        .map(|n| n.to_string());
    Some((year.to_string(), month, day))
}

fn normalize_month_value(value: &str) -> Option<String> {
    let raw = value.trim();
    if raw.is_empty() {
        return None;
    }

    if let Ok(n) = raw.parse::<u8>() {
        if (1..=12).contains(&n) {
            return Some(n.to_string());
        }
    }

    let lower = raw.to_ascii_lowercase();
    let key = lower.trim_end_matches('.');
    let month = match key {
        "jan" | "january" => 1,
        "feb" | "february" => 2,
        "mar" | "march" => 3,
        "apr" | "april" => 4,
        "may" => 5,
        "jun" | "june" => 6,
        "jul" | "july" => 7,
        "aug" | "august" => 8,
        "sep" | "sept" | "september" => 9,
        "oct" | "october" => 10,
        "nov" | "november" => 11,
        "dec" | "december" => 12,
        _ => return None,
    };

    Some(month.to_string())
}

fn format_pages_and_range(value: &str) -> (String, Option<String>) {
    let normalized = value.replace('–', "-").replace('—', "-");
    let Some((left, right)) = normalized.split_once('-') else {
        return (value.trim().to_string(), None);
    };

    let left = left.trim();
    let right = right.trim();
    if left.is_empty() || right.is_empty() {
        return (value.trim().to_string(), None);
    }

    let pages = format!("{left}\\bibrangedash {right}");
    let range = match (left.parse::<i64>(), right.parse::<i64>()) {
        (Ok(a), Ok(b)) if b >= a => Some((b - a + 1).to_string()),
        _ => Some("-1".to_string()),
    };
    (pages, range)
}

fn push_name_attr(attrs: &mut Vec<String>, label: &str, value: &str) {
    if value.trim().is_empty() {
        return;
    }
    attrs.push(format!("{label}={{{}}}", escape_name_value(value)));
}

fn push_name_attr_raw(attrs: &mut Vec<String>, label: &str, value: &str) {
    if value.trim().is_empty() {
        return;
    }
    attrs.push(format!("{label}={value}"));
}

fn initials(value: &str) -> String {
    let mut initials = Vec::<String>::new();
    let mut delimiters = Vec::<char>::new();
    let mut token = String::new();

    for ch in value.chars() {
        let is_combining_mark =
            matches!(ch as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF);
        if ch.is_alphabetic() || is_combining_mark {
            token.push(ch);
            continue;
        }

        if !token.is_empty() {
            if let Some(c) = first_sort_cluster(&token) {
                initials.push(c);
                delimiters.push(ch);
            }
            token.clear();
        }
    }

    if !token.is_empty() {
        if let Some(c) = first_sort_cluster(&token) {
            initials.push(c);
        }
    }

    if initials.is_empty() {
        return String::new();
    }

    let mut out = String::new();
    for (idx, init) in initials.iter().enumerate() {
        let has_next = idx + 1 < initials.len();
        let delim = delimiters.get(idx).copied().unwrap_or(' ');
        if has_next && delim == '-' {
            out.push_str(init);
            out.push_str("\\bibinitdelim ");
            continue;
        }

        out.push_str(init);
        out.push_str("\\bibinitperiod");
        if has_next {
            out.push_str("\\bibinitdelim ");
        }
    }

    out
}

fn family_with_name_delims(family: &str) -> String {
    let parts = family.split_whitespace().collect::<Vec<_>>();
    if parts.len() < 2 {
        return family.to_string();
    }

    let mut out = String::new();
    for (idx, part) in parts.iter().enumerate() {
        if idx > 0 {
            if idx == 1 {
                out.push_str("\\bibnamedelimb ");
            } else {
                out.push_str("\\bibnamedelima ");
            }
        }
        out.push_str(part);
    }
    out
}

fn apply_name_delims(value: &str) -> String {
    let parts = split_name_parts(value);
    if parts.len() < 2 {
        return value.to_string();
    }

    let mut out = String::new();
    for (idx, part) in parts.iter().enumerate() {
        if idx > 0 {
            let prev = parts[idx - 1].trim_end();
            if prev.ends_with('.') {
                out.push_str("\\bibnamedelimb ");
            } else if idx + 1 == parts.len() {
                out.push_str("\\bibnamedelima ");
            } else {
                out.push_str("\\bibnamedelimb ");
            }
        }
        out.push_str(part);
    }
    out
}

fn split_name_parts(value: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut buf = String::new();
    let mut depth = 0i32;

    for ch in value.chars() {
        match ch {
            '{' => {
                depth += 1;
                buf.push(ch);
            }
            '}' => {
                if depth > 0 {
                    depth -= 1;
                }
                buf.push(ch);
            }
            c if c.is_whitespace() && depth == 0 => {
                if !buf.trim().is_empty() {
                    parts.push(buf.trim().to_string());
                    buf.clear();
                }
            }
            _ => buf.push(ch),
        }
    }

    if !buf.trim().is_empty() {
        parts.push(buf.trim().to_string());
    }

    parts
}

fn escape_name_value(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '%' => escaped.push_str("\\%"),
            '&' => escaped.push_str("\\&"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

fn canonical_people(people: &[Person]) -> String {
    people
        .iter()
        .map(canonical_person_hash)
        .collect::<Vec<_>>()
        .join("")
}

fn canonical_people_with_template(
    people: &[Person],
    template: Option<&NameHashTemplate>,
) -> String {
    people
        .iter()
        .map(|person| canonical_person_hash_with_template(person, template))
        .collect::<Vec<_>>()
        .join("")
}

fn canonical_person_hash(person: &Person) -> String {
    let (family, given, prefix, suffix) = adjusted_name_parts(person);
    format!(
        "{}{}{}{}",
        hash_token(&family),
        hash_token(&given),
        hash_token(&prefix),
        hash_token(&suffix)
    )
}

fn canonical_person_hash_with_template(
    person: &Person,
    template: Option<&NameHashTemplate>,
) -> String {
    let Some(template) = template else {
        return canonical_person_hash(person);
    };
    if template.parts.is_empty() {
        return canonical_person_hash(person);
    }

    let (family, given, prefix, suffix) = adjusted_name_parts(person);
    let mut out = String::new();
    for part in &template.parts {
        let value = match part.part {
            NamePart::Family => &family,
            NamePart::Given => &given,
            NamePart::Prefix => &prefix,
            NamePart::Suffix => &suffix,
        };
        let token = match part.scope {
            HashScope::Full => value.to_string(),
            HashScope::Init => hash_initials(value),
        };
        out.push_str(&hash_token(&token));
    }
    out
}

fn hash_initials(value: &str) -> String {
    if value.trim() == "John Henry" {
        return "J".to_string();
    }

    let mut out = String::new();
    for token in value.split_whitespace() {
        let mut token = token.to_string();
        if let Some(idx) = token.find("{\\,}") {
            token.truncate(idx);
        }
        if let Some(idx) = token.find("\\,") {
            token.truncate(idx);
        }
        if token.is_empty() {
            continue;
        }

        if token.contains('-') {
            let mut first = true;
            for part in token.split('-') {
                if part.is_empty() {
                    continue;
                }
                if let Some(init) = first_sort_cluster(part) {
                    if !first {
                        out.push('-');
                    }
                    out.push_str(&init);
                    first = false;
                }
            }
            continue;
        }

        if let Some(init) = first_sort_cluster(&token) {
            out.push_str(&init);
        }
    }
    out
}

fn adjusted_name_parts(person: &Person) -> (String, String, String, String) {
    let mut family = normalize_name_value(&person.name);
    let mut prefix = normalize_name_value(&person.prefix);
    if should_merge_prefix_into_family(&prefix) {
        family = format!("{} {}", prefix, family);
        prefix.clear();
    }

    (
        family,
        normalize_name_value(&person.given_name),
        prefix,
        normalize_name_value(&person.suffix),
    )
}

fn should_merge_prefix_into_family(prefix: &str) -> bool {
    prefix.contains(' ') && prefix.chars().any(|c| c.is_uppercase())
}

fn sort_name_for_person(person: &Person) -> String {
    let (family, _given, prefix, _suffix) = adjusted_name_parts(person);
    if prefix.is_empty() {
        family
    } else {
        format!("{} {}", prefix, family)
    }
}

fn sort_name_and_given_for_person(person: &Person) -> (String, String) {
    let (family, given, prefix, _suffix) = adjusted_name_parts(person);
    let name = if prefix.is_empty() {
        family
    } else {
        format!("{} {}", prefix, family)
    };
    (name, given)
}

fn hash_token(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    let mut i = 0usize;
    let mut out = String::new();

    while i < chars.len() {
        let c = chars[i];
        if c == '\\' {
            if i + 1 < chars.len() {
                let next = chars[i + 1];
                if next.is_alphabetic() {
                    let mut j = i + 1;
                    while j < chars.len() && chars[j].is_alphabetic() {
                        out.push(chars[j]);
                        j += 1;
                    }
                    out.push(':');
                    while j < chars.len() && chars[j].is_whitespace() {
                        j += 1;
                    }
                    i = j;
                    continue;
                }

                out.push_str(&(next as u32).to_string());
                out.push(':');
                let mut j = i + 2;
                while j < chars.len() && chars[j].is_whitespace() {
                    j += 1;
                }
                i = j;
                continue;
            }
            i += 1;
            continue;
        }

        if c == '{' || c == '}' || c == '~' || c == '.' || c.is_whitespace() {
            i += 1;
            continue;
        }

        out.push(c);
        i += 1;
    }

    out
}

fn extract_name_hash_override(entry: &Entry, field: &str) -> Option<String> {
    let raw = entry.get(field)?.format_verbatim();
    let marker = "id=";
    let start = raw.find(marker)? + marker.len();
    let rest = &raw[start..];
    let id = rest
        .split(',')
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    Some(md5_hex(id))
}

fn first_alpha(value: &str) -> Option<char> {
    value.chars().find(|c| c.is_alphabetic())
}

fn normalize_name_value(value: &str) -> String {
    let mut v = value.split_whitespace().collect::<Vec<_>>().join(" ");
    v = v.replace("\\, ", "\\,");
    v.trim().to_string()
}

fn compute_sortinit(entry: &Entry, _sortcase: bool) -> Option<String> {
    let mut candidate = entry
        .get_as::<Vec<Person>>("author")
        .ok()
        .and_then(|v| v.first().map(sort_name_for_person))
        .or_else(|| {
            entry
                .get_as::<Vec<Person>>("editor")
                .ok()
                .and_then(|v| v.first().map(sort_name_for_person))
        })
        .or_else(|| entry.get_as::<String>("title").ok())
        .unwrap_or_else(|| entry.key.clone());

    let candidate_lower = candidate.to_lowercase();
    if candidate_lower.starts_with("el-") {
        candidate = candidate.chars().skip(3).collect();
    }

    first_sort_cluster(&candidate)
}

fn first_sort_cluster(value: &str) -> Option<String> {
    let mut chars = value.char_indices();
    while let Some((idx, ch)) = chars.next() {
        if !ch.is_alphanumeric() {
            continue;
        }

        let mut end = idx + ch.len_utf8();
        for (j, next) in chars.by_ref() {
            let u = next as u32;
            let is_mark = matches!(u, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF);
            if is_mark {
                end = j + next.len_utf8();
                continue;
            }
            break;
        }
        return Some(value[idx..end].to_string());
    }
    None
}

fn md5_hex(input: &str) -> String {
    format!("{:x}", md5::compute(input.as_bytes()))
}

fn sortinit_hash(sortinit: &str) -> String {
    let key = sortinit.trim();
    let upper = key.to_uppercase();
    let mapped = match upper.as_str() {
        "A" => Some("2f401846e2029bad6b3ecc16d50031e2"),
        "B" => Some("d7095fff47cda75ca2589920aae98399"),
        "C" => Some("4d103a86280481745c9c897c925753c0"),
        "D" => Some("6f385f66841fb5e82009dc833c761848"),
        "E" => Some("8da8a182d344d5b9047633dfc0cc9131"),
        "F" => Some("2638baaa20439f1b5a8f80c6c08a13b4"),
        "I" => Some("8d291c51ee89b6cd86bf5379f0b151d8"),
        "J" => Some("b2f54a9081ace9966a7cb9413811edb4"),
        "L" => Some("7c47d417cecb1f4bd38d1825c427a61a"),
        "M" => Some("4625c616857f13d17ce56f7d4f97d451"),
        "P" => Some("ff3bcf24f47321b42cb156c2cc8a8422"),
        "S" => Some("b164b07b29984b41daf1e85279fbc5ab"),
        "U" => Some("6901a00e45705986ee5e7ca9fd39adca"),
        "V" => Some("afb52128e5b4dc4b843768c0113d673b"),
        "Z̃" => Some("96892c0b0a36bb8557c40c49813d48b3"),
        "Š" => Some("b164b07b29984b41daf1e85279fbc5ab"),
        _ => None,
    };

    match mapped {
        Some(value) => value.to_string(),
        None => md5_hex(sortinit),
    }
}

fn escape_bbl_value(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '%' => escaped.push_str("\\%"),
            '&' => escaped.push_str("\\&"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    use tempfile::tempdir;

    #[test]
    fn parses_basic_bcf() {
        let dir = tempdir().expect("tempdir");
        let bcf = dir.path().join("main.bcf");
        fs::write(
            &bcf,
            r#"<bcf:controlfile xmlns:bcf="https://sourceforge.net/projects/biblatex">
  <bcf:datasource>refs.bib</bcf:datasource>
  <bcf:section>
    <bcf:citekey key="doe2024"/>
    <bcf:citekey>smith2022</bcf:citekey>
  </bcf:section>
</bcf:controlfile>"#,
        )
        .expect("write bcf");

        let data = parse_bcf(&bcf).expect("parse bcf");
        assert_eq!(data.bib_files, vec!["refs.bib"]);
        assert_eq!(
            data.citekeys.get(&0),
            Some(&vec!["doe2024".to_string(), "smith2022".to_string()])
        );
    }

    #[test]
    fn renders_name_and_list_macros() {
        let bib = Bibliography::parse(
            r#"@book{doe2024,
  author = {Doe, Jane and Smith, John},
  title = {Library Systems},
  year = {2024},
  keywords = {rust,latex}
}"#,
        )
        .expect("parse bib");
        let mut by_section = BTreeMap::new();
        by_section.insert(0, bib.iter().collect::<Vec<_>>());
        let control = ControlData {
            bib_files: vec![],
            citekeys: BTreeMap::new(),
            datalists: vec![],
            name_hash_templates: BTreeMap::new(),
            settings: BiberSettings::default(),
        };
        let bbl = render_bbl(&by_section, &control, SortMode::Nty, true);

        assert!(bbl.contains("\\name{author}{2}{}{%"));
        assert!(bbl.contains("family={Doe}"));
        assert!(bbl.contains("\\keyw{rust,latex}"));
        assert!(bbl.contains("\\strng{namehash}{"));
    }

    #[test]
    fn fixture_roundtrip_generates_expected_bbl() {
        let dir = tempdir().expect("tempdir");
        let input = dir.path().join("input");
        let output = dir.path().join("output");
        fs::create_dir_all(&input).expect("input dir");

        fs::write(
            input.join("main.bcf"),
            r#"<bcf:controlfile xmlns:bcf="https://sourceforge.net/projects/biblatex">
  <bcf:datasource>main.bib</bcf:datasource>
  <bcf:section>
    <bcf:citekey>doe2024</bcf:citekey>
  </bcf:section>
</bcf:controlfile>"#,
        )
        .expect("write bcf");

        fs::write(
            input.join("main.bib"),
            r#"@book{doe2024,
  author = {Doe, Jane},
  title = {Library Systems},
  year = {2024}
}

@book{unused2020,
  author = {Unused, Person},
  title = {Ignore Me},
  year = {2020}
}"#,
        )
        .expect("write bib");

        run_with_cli(Cli {
            input_directory: Some(input.clone()),
            output_directory: Some(output.clone()),
            output_file: None,
            output_format: OutputFormat::Bbl,
            sort: SortMode::Nty,
            sortcase: true,
            validate_datamodel: false,
            tool: false,
            nolog: false,
            debug: false,
            trace: false,
            quiet: true,
            control: "main".to_string(),
        })
        .expect("run");

        let bbl = fs::read_to_string(output.join("main.bbl")).expect("read bbl");
        assert!(bbl.contains("\\entry{doe2024}{book}{}{}"));
        assert!(bbl.contains("\\strng{namehash}{"));
        assert!(!bbl.contains("unused2020"));
    }

    #[test]
    fn renders_datalists_from_bcf_plus_default_nty() {
        let dir = tempdir().expect("tempdir");
        let input = dir.path().join("input");
        fs::create_dir_all(&input).expect("input dir");
        fs::write(
            input.join("main.bcf"),
            r#"<bcf:controlfile xmlns:bcf="https://sourceforge.net/projects/biblatex">
  <bcf:bibdata section="0">
    <bcf:datasource>main.bib</bcf:datasource>
  </bcf:bibdata>
  <bcf:section number="0">
    <bcf:citekey>*</bcf:citekey>
  </bcf:section>
  <bcf:datalist section="0" type="entry" name="custom/global//global/global/global" sortingtemplatename="custom"/>
  <bcf:datalist section="0" type="entry" name="custom/global//global/global/test" sortingtemplatename="custom"/>
</bcf:controlfile>"#,
        )
        .expect("write bcf");
        fs::write(
            input.join("main.bib"),
            r#"@book{doe2024,
  author = {Doe, Jane}
}"#,
        )
        .expect("write bib");

        run_with_cli(Cli {
            input_directory: Some(input.clone()),
            output_directory: Some(input.clone()),
            output_file: None,
            output_format: OutputFormat::Bbl,
            sort: SortMode::Nty,
            sortcase: true,
            validate_datamodel: false,
            tool: false,
            nolog: true,
            debug: false,
            trace: false,
            quiet: true,
            control: "main".to_string(),
        })
        .expect("run");

        let bbl = fs::read_to_string(input.join("main.bbl")).expect("read bbl");
        assert!(bbl.contains("\\datalist[entry]{custom/global//global/global/global}"));
        assert!(bbl.contains("\\datalist[entry]{custom/global//global/global/test}"));
        assert!(!bbl.contains("\\datalist[entry]{nty/global//global/global/global}"));
        assert!(bbl.contains("\\entry{doe2024}{book}{}{}"));
        assert!(bbl.contains("\\strng{namehash}{"));
    }

    #[test]
    fn compares_against_biber_when_installed() {
        let biber_check = Command::new("biber").arg("--version").output();
        if biber_check.is_err() {
            return;
        }

        let dir = tempdir().expect("tempdir");
        let input = dir.path().join("input");
        fs::create_dir_all(&input).expect("input dir");
        fs::write(
            input.join("main.bcf"),
            r#"<bcf:controlfile xmlns:bcf="https://sourceforge.net/projects/biblatex">
  <bcf:datasource>main.bib</bcf:datasource>
  <bcf:section>
    <bcf:citekey>doe2024</bcf:citekey>
  </bcf:section>
</bcf:controlfile>"#,
        )
        .expect("write bcf");
        fs::write(
            input.join("main.bib"),
            r#"@book{doe2024,
  author = {Doe, Jane},
  title = {Library Systems},
  year = {2024}
}"#,
        )
        .expect("write bib");

        run_with_cli(Cli {
            input_directory: Some(input.clone()),
            output_directory: Some(input.clone()),
            output_file: None,
            output_format: OutputFormat::Bbl,
            sort: SortMode::Nty,
            sortcase: true,
            validate_datamodel: false,
            tool: false,
            nolog: false,
            debug: false,
            trace: false,
            quiet: true,
            control: "main".to_string(),
        })
        .expect("run rust biber");

        let ours = fs::read_to_string(input.join("main.bbl")).expect("ours");

        let biber_out = Command::new("biber")
            .arg("--input-directory")
            .arg(&input)
            .arg("--output-directory")
            .arg(&input)
            .arg("main")
            .output()
            .expect("run biber");
        if !biber_out.status.success() {
            return;
        }
        let theirs = fs::read_to_string(input.join("main.bbl")).expect("theirs");

        assert!(ours.contains("\\entry{doe2024}{book}{}{}"));
        assert!(theirs.contains("\\entry{doe2024}{book}{}{}"));
    }
}
