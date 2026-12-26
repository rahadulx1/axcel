//! Which formulas compute the same wherever they stand, as long as the
//! cells they read hold the same: `=A5*2` moved along with A5 needs no
//! calculating again, while `=ROW()` does, and so does anything that asks
//! where a cell is, how it looks or what the book calls it.

use super::Expr;
use crate::{Axis, CellRange};

impl Expr {
    /// Whether the formula computes the same after it and all it reads
    /// move, each range as one block. It is said only of formulas made of
    /// what is known here to look at nothing but the values read; `false`
    /// just means calculating again.
    ///
    /// Ranges of whole rows or columns are left out: they stay as they are
    /// while cells move about inside them.
    pub(crate) fn is_steady(&self) -> bool {
        match self {
            Self::Number(_)
            | Self::Text(_)
            | Self::Bool(_)
            | Self::Error(_)
            | Self::Empty
            | Self::Ref(_) => true,
            Self::Range(r) | Self::SheetRef(_, r) => !spans_an_axis(*r),
            Self::Unary(_, x) => x.is_steady(),
            Self::Binary(_, l, r) => l.is_steady() && r.is_steady(),
            Self::Call(name, args) => {
                looks_at_values_only(name.as_str()) && args.iter().all(Self::is_steady)
            }
            _ => false,
        }
    }
}

fn spans_an_axis(r: CellRange) -> bool {
    [Axis::Rows, Axis::Cols]
        .iter()
        .any(|axis| (axis.of(r.start), axis.of(r.end)) == (0, axis.size() - 1))
}

/// Functions whose result comes from the values of their arguments alone.
/// SUMIF and AVERAGEIF are not here: they read past the end of a range
/// given shorter than the other.
fn looks_at_values_only(name: &str) -> bool {
    matches!(
        name,
        "SUM"
            | "AVERAGE"
            | "MIN"
            | "MAX"
            | "COUNT"
            | "COUNTA"
            | "COUNTBLANK"
            | "PRODUCT"
            | "MEDIAN"
            | "LARGE"
            | "SMALL"
            | "SUMPRODUCT"
            | "SUMIFS"
            | "COUNTIF"
            | "COUNTIFS"
            | "AVERAGEIFS"
            | "IF"
            | "IFS"
            | "IFERROR"
            | "IFNA"
            | "SWITCH"
            | "AND"
            | "OR"
            | "NOT"
            | "XOR"
            | "ABS"
            | "SIGN"
            | "SQRT"
            | "POWER"
            | "EXP"
            | "LN"
            | "LOG"
            | "LOG10"
            | "INT"
            | "TRUNC"
            | "MOD"
            | "ROUND"
            | "ROUNDUP"
            | "ROUNDDOWN"
            | "MROUND"
            | "LEN"
            | "LEFT"
            | "RIGHT"
            | "MID"
            | "UPPER"
            | "LOWER"
            | "PROPER"
            | "TRIM"
            | "CONCATENATE"
            | "CONCAT"
            | "TEXTJOIN"
            | "TEXT"
            | "VALUE"
            | "EXACT"
            | "FIND"
            | "SEARCH"
            | "SUBSTITUTE"
            | "REPLACE"
            | "REPT"
            | "DATE"
            | "YEAR"
            | "MONTH"
            | "DAY"
            | "WEEKDAY"
            | "EDATE"
            | "EOMONTH"
            | "HOUR"
            | "MINUTE"
            | "SECOND"
            | "ISBLANK"
            | "ISNUMBER"
            | "ISTEXT"
            | "ISERROR"
            | "ISNA"
            | "ISERR"
            | "ISLOGICAL"
            | "VLOOKUP"
            | "HLOOKUP"
            | "XLOOKUP"
            | "MATCH"
            | "XMATCH"
            | "INDEX"
    )
}

#[cfg(test)]
mod tests {
    use crate::formula::parse_with;

    #[test]
    fn only_formulas_of_values_are_steady() {
        let steady = |src: &str| parse_with(src, &|_| None).unwrap().is_steady();
        for src in [
            "A1*2+B1",
            "-A1%",
            "SUM(A1:A9)",
            "IF(A1>3,VLOOKUP(B1,$D$1:$E$9,2,FALSE),\"\")",
            "COUNTIFS($A$1:$A$9,A1)&\" of \"&LEN(B1)",
        ] {
            assert!(steady(src), "{src}");
        }
        for src in [
            "ROW()",
            "ROW(A1)",
            "A1+COLUMN()",
            "SUM(A:A)",
            "MATCH(1,A:A,0)",
            "SUM(1:1)",
            "NOW()",
            "OFFSET(A1,1,0)",
            "INDIRECT(\"A1\")",
            "CELL(\"row\",A1)",
            "FORMULATEXT(A1)",
            "SUBTOTAL(9,A1:A9)",
            "SUMIF(A1:A9,1,C1)",
            "Rate*A1",
            "SINGLE(A1:A9)",
        ] {
            assert!(!steady(src), "{src}");
        }
    }
}
