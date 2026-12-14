//! Plain-data table transport. All u64 output is canonical decimal text.

use super::*;
use rwg_value::names::ident;

pub(super) fn object<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Map(entries.into_iter().map(|(k, v)| (k.into(), v)).collect())
}
pub(super) fn number(value: u64) -> Value {
    value.to_string().into()
}
pub(super) fn text(value: &Value) -> Result<&str, String> {
    match value {
        Value::String(s) => Ok(s),
        _ => Err("expected a table string".into()),
    }
}
pub(super) fn required<'a>(value: &'a Value, key: &str) -> Result<&'a Value, String> {
    value
        .get(key)
        .ok_or_else(|| format!("missing table property {key}"))
}
pub(super) fn array(value: &Value) -> Result<&[Value], String> {
    value
        .as_array()
        .ok_or_else(|| "expected a table array".into())
}
pub(super) fn integer(value: &Value) -> Result<u64, String> {
    match value {
        Value::String(s) if !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) => {
            s.parse().map_err(|_| "table integer exceeds u64".into())
        }
        Value::Int(v) if *v >= 0 => Ok(*v as u64),
        Value::Int64(v) if (0..=9_007_199_254_740_991).contains(v) => Ok(*v as u64),
        Value::Float(v)
            if v.is_finite() && *v >= 0.0 && *v <= 9_007_199_254_740_991.0 && v.fract() == 0.0 =>
        {
            Ok(*v as u64)
        }
        _ => Err(
            "table integers require a decimal u64 string or a safe nonnegative JS integer".into(),
        ),
    }
}
pub(super) fn boolean(value: &Value, key: &str) -> Result<bool, String> {
    match value.get(key) {
        None | Some(Value::Undefined) => Ok(false),
        Some(Value::Bool(v)) => Ok(*v),
        _ => Err(format!("table property {key} must be boolean")),
    }
}
fn optional_number(value: Option<&Value>) -> Result<Option<u64>, String> {
    match value {
        None | Some(Value::Null | Value::Undefined) => Ok(None),
        Some(v) => integer(v).map(Some),
    }
}
fn optional_u32(value: Option<&Value>) -> Result<Option<u32>, String> {
    optional_number(value)?
        .map(|v| u32::try_from(v).map_err(|_| "tree metadata exceeds u32".into()))
        .transpose()
}
fn list(value: &Value, key: &str) -> Result<Vec<ColumnId>, String> {
    value
        .get(key)
        .map(|v| array(v)?.iter().map(|v| Ok(text(v)?.into())).collect())
        .unwrap_or_else(|| Ok(Vec::new()))
}
pub(super) fn source_column(value: &Value) -> Result<SourceColumn, String> {
    let id = text(required(value, ident::ID)?)?;
    let caps = value.get(ident::CAPABILITIES).unwrap_or(&Value::Null);
    if !matches!(caps, Value::Null | Value::Undefined | Value::Map(_)) {
        return Err("column capabilities must be an object".into());
    }
    Ok(SourceColumn {
        id: id.into(),
        label: value
            .get(ident::LABEL)
            .map(text)
            .transpose()?
            .unwrap_or(id)
            .into(),
        capabilities: ColumnCapabilities {
            sortable: boolean(caps, ident::SORTABLE)?,
            searchable: boolean(caps, ident::SEARCHABLE)?,
            filterable: boolean(caps, ident::FILTERABLE)?,
            editable: boolean(caps, ident::EDITABLE)?,
        },
    })
}
pub(super) fn info(value: &Value) -> Result<SourceInfo, String> {
    Ok(SourceInfo {
        view: optional_number(value.get(ident::VIEW))?.unwrap_or(0),
        revision: integer(required(value, ident::REVISION)?)?,
        row_count: optional_number(value.get(ident::ROW_COUNT))?,
    })
}
fn row(value: &Value) -> Result<RowData, String> {
    let tree = match value.get(ident::TREE) {
        None | Some(Value::Null | Value::Undefined) => None,
        Some(t) => Some(TreeRow {
            parent: optional_number(t.get(ident::PARENT))?.map(RowId),
            level: u32::try_from(integer(required(t, ident::LEVEL)?)?)
                .map_err(|_| "tree level exceeds u32")?,
            expandable: boolean(t, ident::EXPANDABLE)?,
            expanded: boolean(t, ident::EXPANDED)?,
            position_in_set: optional_u32(t.get(ident::POSITION_IN_SET))?,
            set_size: optional_u32(t.get(ident::SET_SIZE))?,
        }),
    };
    let selected = match value.get(ident::SELECTED) {
        None | Some(Value::Null | Value::Undefined) => None,
        Some(Value::Bool(v)) => Some(*v),
        _ => return Err("row.selected must be boolean or null".into()),
    };
    Ok(RowData {
        id: RowId(integer(required(value, ident::ID)?)?),
        fields: required(value, ident::FIELDS)?.clone(),
        tree,
        selected,
        selected_columns: list(value, ident::SELECTED_COLUMNS)?,
    })
}
pub(super) fn rows(value: &Value) -> Result<RowsReply, String> {
    let mut count = 0;
    let blocks = array(required(value, ident::BLOCKS)?)?
        .iter()
        .map(|block| {
            let rows = array(required(block, ident::ROWS)?)?;
            count += rows.len();
            if count > 4096 {
                return Err("table page exceeds 4096 records".into());
            }
            Ok(RowsBlock {
                template: text(required(block, ident::TEMPLATE)?)?.into(),
                rows: rows.iter().map(row).collect::<Result<_, _>>()?,
            })
        })
        .collect::<Result<_, String>>()?;
    Ok(RowsReply {
        id: integer(required(value, ident::ID)?)?,
        view: integer(required(value, ident::VIEW)?)?,
        revision: integer(required(value, ident::REVISION)?)?,
        start: integer(required(value, ident::START)?)?,
        blocks,
        reached_end: boolean(value, ident::REACHED_END)?,
    })
}
pub(super) fn found(value: &Value) -> Result<FindReply, String> {
    let found = match required(value, ident::FOUND)? {
        Value::Null => None,
        v => Some(FoundRow {
            id: RowId(integer(required(v, ident::ID)?)?),
            position: integer(required(v, ident::POSITION)?)?,
        }),
    };
    Ok(FindReply {
        id: integer(required(value, ident::ID)?)?,
        view: integer(required(value, ident::VIEW)?)?,
        revision: integer(required(value, ident::REVISION)?)?,
        found,
    })
}
pub(super) fn edited(value: &Value) -> Result<EditReply, String> {
    let outcome = required(value, ident::OUTCOME)?;
    let outcome = match (outcome.get(ident::ACCEPTED), outcome.get(ident::REJECTED)) {
        (Some(v), None) => EditOutcome::Accepted(v.clone()),
        (None, Some(v)) => EditOutcome::Rejected(text(v)?.into()),
        _ => return Err("edit outcome requires exactly one of accepted/rejected".into()),
    };
    Ok(EditReply {
        id: integer(required(value, ident::ID)?)?,
        view: integer(required(value, ident::VIEW)?)?,
        revision: integer(required(value, ident::REVISION)?)?,
        outcome,
    })
}
pub(super) fn range(r: &std::ops::Range<u64>) -> Value {
    object([(ident::START, number(r.start)), (ident::END, number(r.end))])
}
pub(super) fn query(q: &Query) -> Value {
    object([
        (
            ident::SORT,
            Value::Array(
                q.sort
                    .iter()
                    .map(|s| {
                        object([
                            (ident::COLUMN, s.column.0.as_ref().into()),
                            (ident::DESCENDING, Value::Bool(s.descending)),
                        ])
                    })
                    .collect(),
            ),
        ),
        (
            ident::FILTERS,
            Value::Array(
                q.filters
                    .iter()
                    .map(|f| {
                        object([
                            (ident::COLUMN, f.column.0.as_ref().into()),
                            (ident::TEXT, f.text.as_str().into()),
                        ])
                    })
                    .collect(),
            ),
        ),
        (ident::EXPANDED, ids(&q.expanded)),
        (ident::COLLAPSED, ids(&q.collapsed)),
    ])
}
fn ids(rows: &[RowId]) -> Value {
    Value::Array(rows.iter().map(|r| number(r.0)).collect())
}
fn columns(cols: &[ColumnId]) -> Value {
    Value::Array(cols.iter().map(|c| c.0.as_ref().into()).collect())
}
fn cells(cells: &[SelectedCell]) -> Value {
    Value::Array(
        cells
            .iter()
            .map(|c| {
                object([
                    (ident::ROW, number(c.row.0)),
                    (ident::COLUMN, c.column.0.as_ref().into()),
                ])
            })
            .collect(),
    )
}
pub(super) fn selection(s: &SelectionSnapshot) -> Value {
    object([
        (ident::EPOCH, number(s.epoch)),
        (ident::ROWS, ids(&s.rows)),
        (ident::CELLS, cells(&s.cells)),
        (ident::EXCLUDED, ids(&s.excluded)),
        (ident::EXCLUDED_CELLS, cells(&s.excluded_cells)),
        (
            ident::RANGES,
            Value::Array(
                s.ranges
                    .iter()
                    .map(|r| {
                        object([
                            (ident::VIEW, number(r.view)),
                            (ident::REVISION, number(r.revision)),
                            (ident::QUERY, query(&r.query)),
                            (ident::ROWS, range(&r.rows)),
                            (ident::COLUMNS, columns(&r.columns)),
                        ])
                    })
                    .collect(),
            ),
        ),
    ])
}
