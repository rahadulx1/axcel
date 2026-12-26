//! The Review tab. Left out: Proofing's Thesaurus and Workbook Statistics,
//! Performance and Accessibility (axcel has none of their commands),
//! Language, Changes and Ink (online services, co-authoring, ink), Unshare
//! Workbook.

use super::*;

pub const REVIEW: Tab = Tab {
    id: "review",
    label: "Review",
    keytip: "R",
    context: None,
    steps: steps::REVIEW,
    groups: &[
        Group {
            id: "review.proofing",
            label: "Proofing",
            keytip: "ZF",
            icon: fluent("text_grammar_checkmark"),
            controls: &[button(
                "review.proofing.spelling",
                "Spelling...",
                "S",
                fluent("text_grammar_checkmark"),
                act!(ra::Spelling),
            )
            .says("Check the spelling of the text in the cells.")],
            launcher: None,
            templates: &[
                Template(&[Large("spelling")]),
                Template(&[Stack(3, &[Lab("spelling")])]),
            ],
        },
        Group {
            id: "review.comments",
            label: "Comments",
            keytip: "ZC",
            icon: fluent("comment_multiple"),
            controls: &[
                button(
                    "review.comments.new_comment",
                    "New Comment",
                    "C",
                    fluent("comment_add"),
                    act!(ra::NewComment),
                )
                .says("Start a comment thread on the cell."),
                button(
                    "review.comments.delete",
                    "Delete",
                    "D",
                    fluent("comment_dismiss"),
                    act!(ra::DeleteComment),
                )
                .says("Delete the cell's comment thread."),
                button(
                    "review.comments.previous_comment",
                    "Previous Comment",
                    "V",
                    fluent("comment_arrow_left"),
                    Run::Missing,
                )
                .missing(),
                button(
                    "review.comments.next_comment",
                    "Next Comment",
                    "N",
                    fluent("comment_arrow_right"),
                    Run::Missing,
                )
                .missing(),
                toggle(
                    "review.comments.show_comments",
                    "Show Comments",
                    "H1",
                    fluent("comment_multiple"),
                    act!(ra::ShowComments),
                )
                .with(st::show_comments)
                .says("Show the pane that lists the sheet's comment threads."),
            ],
            launcher: None,
            templates: &[
                Template(&[
                    Large("new_comment"),
                    Large("delete"),
                    Large("previous_comment"),
                    Large("next_comment"),
                    Large("show_comments"),
                ]),
                Template(&[
                    Large("new_comment"),
                    Large("delete"),
                    Stack(
                        3,
                        &[
                            Lab("previous_comment"),
                            Lab("next_comment"),
                            Lab("show_comments"),
                        ],
                    ),
                ]),
                Template(&[
                    Large("new_comment"),
                    Large("delete"),
                    Stack(
                        3,
                        &[
                            Ico("previous_comment"),
                            Ico("next_comment"),
                            Ico("show_comments"),
                        ],
                    ),
                ]),
            ],
        },
        Group {
            id: "review.notes",
            label: "Notes",
            keytip: "Z3",
            icon: fluent("note"),
            controls: &[
                dropdown("review.notes.notes", "Notes", "T", fluent("note"), |_| {
                    vec![
                        MenuItem::action("New Note", ra::EditNote),
                        MenuItem::action("Edit Note", ra::EditNote),
                        MenuItem::action("Delete Note", ra::DeleteNote),
                        MenuItem::separator(),
                        ra::missing_item("Previous Note"),
                        ra::missing_item("Next Note"),
                        ra::missing_item("Show/Hide Note"),
                        ra::missing_item("Show All Notes"),
                        ra::missing_item("Convert to Comments"),
                    ]
                })
                .says("Add a note to the cell, change it or delete it."),
            ],
            launcher: None,
            templates: &[Template(&[Large("notes")])],
        },
        Group {
            id: "review.protect",
            label: "Protect",
            keytip: "ZH",
            icon: fluent("lock_closed"),
            controls: &[
                button(
                    "review.protect.protect_sheet",
                    "Protect Sheet...",
                    "PS",
                    axcel("protect_sheet"),
                    Run::Action(|f| {
                        if f.sheet_protected {
                            Box::new(ra::UnprotectSheet)
                        } else {
                            Box::new(ra::ProtectSheet)
                        }
                    }),
                )
                .with(st::protect_sheet)
                .says("Keep the sheet's cells from being changed, or allow it again."),
                toggle(
                    "review.protect.protect_workbook",
                    "Protect Workbook...",
                    "PW",
                    axcel("protect_workbook"),
                    Run::Action(|f| {
                        if f.workbook_protected {
                            Box::new(ra::UnprotectWorkbook)
                        } else {
                            Box::new(ra::ProtectWorkbook)
                        }
                    }),
                )
                .with(st::protect_workbook)
                .says("Keep sheets from being added, moved, renamed or deleted."),
                button(
                    "review.protect.allow_edit_ranges",
                    "Allow Edit Ranges",
                    "U1",
                    axcel("allow_edit_ranges"),
                    act!(ra::AllowEditRanges),
                )
                .says("Name ranges that stay open on a protected sheet."),
            ],
            launcher: None,
            templates: &[Template(&[
                Large("protect_sheet"),
                Large("protect_workbook"),
                Large("allow_edit_ranges"),
            ])],
        },
    ],
};
