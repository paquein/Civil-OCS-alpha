# Dialogs hunt (bug hunt 41, #2296)

Every `DialogDef` the Civil-OCS commands build, one row per construction site
(`crates/civil_plugin/src/commands/`). Rows are keyed on the file and the
number of `DialogDef::new` in it, not on line numbers (which move with every
edit above them): `dialogs_hunt.rs::every_dialog_has_a_row_in_the_hunt_doc`
fails when a file's row count and dialog count disagree.

The checks, run through the fake host by `dialogs_hunt.rs`:

- **A Cancel** — ends the command, does not ask for the dialog again, writes no
  project file and leaves the drawing alone.
- **B Values** — blank, zero, NaN, negative and sentinel values never panic; a
  refusal reopens the dialog with a message and the values as given. Every
  numeric field is `Text`: the host parses a `Number` itself (a junk entry
  becomes its default) and clamps it to `min`, so the typed value would be lost
  before the plugin sees it. Three dialogs used `Number` and were changed.
- **C Defaults** — every default is finite and inside its bounds; answering with
  the defaults walks every step of the dialog to OK, its pick, or a refusal with
  a message.
- **D Dropdowns** — never empty, and every default index is in range.
- **E Deleted object** — the object a dropdown names (or the file behind a
  choice) deleted while the dialog is open: the answer refuses in the dialog or
  dispatches a line the typed command refuses. Never a panic.
- **F Pick rules** (plugin_host.rs) — an OK never dispatches into a pick or
  another dialog, and a completed pick never opens a dialog.

`sweep` means the tests in `dialogs_hunt.rs` drove it with a bare command and a
project holding surfaces, an alignment, profiles, points, a grading, a corridor
and an assembly copy (105 commands). `direct` means the bare command cannot
reach it (an argument, a pick or a missing object comes first), and its own
module's dialog tests drive it; the tests are named where they exist.

| File | Dialog | Command | Checks | Note |
|---|---|---|---|---|
| `profile_bestfit.rs` | Best-fit profile | `RD_PROFBESTFIT` | sweep | bare command opens it |
| `prof_spec_check.rs` | Profile Spec Check | `RD_PROFSPECCHECK` | direct | inputs step; Check runs the check from the project's files, writing nothing; direct `SpecDialog` tests |
| `prof_spec_check.rs` | Profile Spec Check (results) | `RD_PROFSPECCHECK` | direct | second step: the issues; Place table moves to the table pick, which dispatches with `AT=` (Enter: `NOTABLE`) |
| `alignment_add.rs` | Add Line or Arc | `RD_ALIGNADD` | sweep | defaults refuse (blank radius); kept |
| `water_drop.rs` | Water Drop | `RD_WATERDROP` | sweep | |
| `grading.rs` | Raise / lower pad | `RD_PADRAISE` | sweep | pad + DZ |
| `grading.rs` | Balance pad | `RD_PADBALANCE` | sweep | |
| `grading.rs` | Pad volumes | `RD_PADVOLUME` | sweep | |
| `grading.rs` | Create pad | `RD_PAD` | sweep | OK moves to its footprint pick, no dispatch |
| `featline.rs` | Create feature line | `RD_FEATLINE` | sweep | 2 pages; a polyline source picks inside the same command (`then`), others dispatch |
| `featline.rs` | Edit feature line elevations | `RD_FEATEDIT` | sweep | 2 pages; table in pages of 20 rows (choice + "show"), dispatches typed ELEV=/GRADE= |
| `featline.rs` | Grade from feature line | `RD_FEATGRADE` | sweep | 2 pages; dispatches the typed line |
| `featline.rs` | Feature line grading volumes | `RD_FEATVOLUME` | sweep | BALANCE needs one grading |
| `featline.rs` | Delete feature line or grading | `RD_FEATDELETE` | sweep | |
| `profelements.rs` | Elements of '<profile>' | `RD_PROFELEMENTS` | sweep | |
| `profelements.rs` | Profile elements | `RD_PROFELEMENTS` | direct | step after the table; profelements tests |
| `profile_layout.rs` | Profile layout | `RD_PROFLAYOUT` | sweep | |
| `layout_align.rs` | Alignment from layout entities | `RD_LAYOUTALIGN` | sweep | |
| `layout_align.rs` | Joins for '<alignment>' | `RD_LAYOUTALIGN` | direct | `JoinsDialog`: `the_dialog_keeps_values_on_a_refusal_and_dispatches_the_default_join_once`, `a_ticked_dialog_dispatches_askjoins_and_one_dialog_asks_every_pair` |
| `quick_profile.rs` | Quick Profile | `RD_QUICKPROFILE` | sweep | |
| `corridor_restore.rs` | Restore corridor | `RD_CORRRESTORE` | direct | `corr_restore_dialog_lists_deleted_corridors_and_dispatches` |
| `batch_delete.rs` | Delete profiles / surfaces / corridors (title per command) | `RD_PROFILEDELETE`, `RD_SURFDELETE`, `RD_CORRDELETE` | sweep | tick list as `RD_ALIGNDELETE`'s (profile rows `alignment / profile`): defaults refuse (nothing ticked); a ticked blocked object refuses in the list. Second step confirms; its Delete dispatches `NAMES=`; direct `batch_delete` tests |
| `dialog_rules.rs` | the confirm for a name in use (titled as its dialog) | `RD_PROFILESURF`, `RD_PVI`, `RD_CORRIDOR` | direct | batch 9: shown after the form only when its name is a profile of the alignment (`Replaces the existing profile …`) or a corridor of the project (`Updates the existing corridor …`). **Replace** / **Update** goes on as the form would (dispatch, or the form's own pick); Cancel goes back to the form. Never after a pick: `RD_PVI` with a view pick to come does not ask. Direct tests in `profile.rs` and `corridor.rs` |
| `corridor_edit.rs` | Edit corridor | `RD_CORREDIT` | direct | `corr_edit_dialog_dispatches_the_chosen_corridor`, `corr_edit_opens_one_asks_among_several_and_names_what_is_missing`; the picker only comes with two or more corridors, and Open dispatches the typed form, which opens the composer window and takes no pick |
| `intersection.rs` | Create intersection | `RD_INTERSECTION` | sweep | two alignment choices, R, offset, assembly choice (first entry: the road's own roadside), name; the same road twice or a bad R reopens with the values; Create dispatches the typed form, no pick; direct `intersection_dialog_dispatches_the_typed_form_and_reopens_on_errors` |
| `intersection.rs` | Create cul-de-sac | `RD_CULDESAC` | sweep | road, R, RR, offset, cross-fall, assembly, name; direct `culdesac_dialog_dispatches_the_typed_form` |
| `catchment.rs` | Catchment | `RD_CATCHMENT` | sweep | |
| `align_from_corr.rs` | Alignment from Corridor | `RD_ALIGNFROMCORR` | sweep | changing corridor/code reopens with the reason; kept |
| `surface_dem.rs` | Grid volume surface | `RD_SURFVOLGRID` | sweep | |
| `surface_voltin.rs` | TIN volume surface | `RD_SURFVOLTIN` | direct | `dialog_defaults_lines_and_refusals` |
| `super_view.rs` | Superelevation view | `RD_SUPERVIEW` | direct | `the_dialog_owns_the_pick_and_dispatches_once_with_the_corner`, `a_bad_value_reopens_the_dialog_and_cancel_ends` |
| `reports.rs` | Alignment reports | `RD_ALIGNREPORT` | sweep | |
| `reports.rs` | Profile reports | `RD_PROFREPORT` | sweep | |
| `reports.rs` | Section report | `RD_SECTIONREPORT` | sweep | |
| `river.rs` | Which river to compute | `RD_RIVERRUN` (bare, several rivers) | direct | OK dispatches `RD_RIVERRUN <name>` |
| `river.rs` | River model (five pages) | `RD_RIVER` | sweep | Save checks the model, saves it and dispatches `RD_RIVER <name> INFO` or `RD_RIVERRUN <name>`, never a pick; `the_page_dialog_saves_and_dispatches_without_a_pick` |
| `pipes.rs` | Compute a pipe network | `RD_PIPERUN` (bare, several networks) | direct | OK dispatches `RD_PIPERUN <name>` (and `DESIGN` when ticked) |
| `pipes.rs` | Pipe network (three pages) | `RD_PIPENET` | sweep | Each page checks its values (a refusal reopens it with the typed values kept); the last page dispatches `RD_PIPENET <name> …` or, for Pick, closes and owns its pick (clicks, then Enter dispatches); `the_page_dialog_dispatches_the_typed_line_and_owns_its_pick` |
| `parcel_dialogs.rs` | Create parcels (two pages for a right of way) | `RD_PARCEL` | direct | OK closes and owns the selection (Enter dispatches `RD_PARCEL POLY=…`/`SEGMENTS=…`), or dispatches `RD_PARCEL ROW …`; a refusal reopens the page; `parcel_dialog_selects_after_ok_and_makes_a_right_of_way` |
| `parcel_dialogs.rs` | Subdivide a parcel (two pages) | `RD_PARCELSUB` | direct | OK lays the lots out as a trial before dispatching, never a pick; `sub_dialog_dry_runs_the_layout_before_dispatching` |
| `parcel_dialogs.rs` | Parcel reports | `RD_PARCELREPORT` | direct | `report_dialog_builds_the_typed_line` |
| `survey.rs` | Traverse (two pages) | `RD_TRAVERSE` | direct | page 1 reads the file or courses as a trial, page 2 builds and reduces the traverse; a refusal reopens the page; Save dispatches `RD_TRAVERSE <name> …`, never a pick; `bare_commands_open_dialogs_and_their_lines_run` |
| `survey.rs` | Adjust traverse | `RD_TRAVADJUST` | direct | OK adjusts as a trial and dispatches `RD_TRAVADJUST <name> METHOD= ANGLES=`; `bare_commands_open_dialogs_and_their_lines_run` |
| `conflicts.rs` | Interference check (page 1; pages 2–4 the clearance rules) | `RD_CONFLICTS` | direct | page 1 dispatches `RD_CONFLICTS NETS= SURF= ALIGN=` or goes on to the rules pages; a bad value reopens its page with the reason; page 4 dispatches `RD_CONFLICTS RULES …` with the whole table, never a pick; `rules_typed_and_by_the_dialog` |
| `rpt.rs` | Reports (two pages; one report from an `RD_RPT…` button) | `RD_REPORTS`, every `RD_RPT…` bare | sweep | |
| `drainage.rs` | Ditch Marks | `RD_DITCHMARKS` | sweep | offset is Text (was a `Number`, which the host clamps or replaces, losing the typed value); junk, 0 and negatives are refused by the typed rule and kept |
| `surface_restore.rs` | Restore surface | `RD_SURFRESTORE` | direct | `surf_restore_dialog_lists_deleted_surfaces_and_dispatches`, `surf_restore_dialog_keeps_a_name_with_spaces_at_its_ends` |
| `corridor.rs` | Corridor Surface | `RD_CORRIDORSURF` | sweep; new layout 2026-11-25 | Corridor, Link code, Name; Options: Boundary codes, Overhang |
| `corridor.rs` | Corridor | `RD_CORRIDOR` | sweep | needs the assembly copy the fixture saves |
| `corridor.rs` | Superelevation | `RD_SUPERELEV` | sweep; new layout 2026-11-25 | Alignment, then the five main values as Number fields; Options: runoff on tangent, rollover, balance |
| `corridor_region_dialog.rs` | Add Region / Split Region | `RD_CORRADDREGION`, `RD_CORRSPLIT` | direct | the sweep fixture has no corridor; Cancel, a bad station and the picks are driven in `corridor_region_tests.rs` |
| `edge_grips.rs` | Remove Edge | `RD_CORREDGE` | direct | the sweep fixture has no edge line (bare, the command says so and opens nothing); the list and the dispatched `REMOVE` line are driven in `edge_grips_tests.rs` |
| `corridor_hatch.rs` | Plan Hatch (corridor list) | `RD_CORRHATCH` | direct | corridor_hatch.rs tests; skipped with one corridor |
| `corridor_hatch.rs` | Plan Hatch (shapes) | `RD_CORRHATCH` | direct | corridor_hatch.rs tests (presets, ticks to Custom, paging over 16, all corridors) |
| `corridor_hatch_legend.rs` | Plan Hatch Legend | `RD_CORRHATCHLEGEND` | takes the corner pick itself, then dispatches `AT=` | corridor_hatch_legend.rs tests (place picks here, remove dispatches, refusal reopens); shown with several corridors or a legend already placed |
| `corridor_style.rs` | Corridor styles | `RD_CORRSTYLE` | sweep | also `the_dialog_lists_the_corridors_codes_and_dispatches_what_changed` (table rows, a refused colour, the project/corridor choice) |
| `corridor.rs` | Superelevation table of '<name>' | `RD_SUPEREDIT` | direct | table dialog tests (#2239); bare starts an alignment pick first |
| `rail_cant.rs` | Rail Cant | `RD_RAILCANT` | sweep | |
| `figures.rs` | Survey Figures | `RD_FIGURES` | sweep | |
| `rename.rs` | Rename <noun> | `RD_ALIGNRENAME`, `RD_PROFRENAME`, `RD_SURFRENAME`, `RD_CORRIDORRENAME` | sweep | one dialog for the four rename commands |
| `common.rs` | Import dialog (title per command) | `RD_SURFDEM`, `RD_SURFGRID`, `RD_PROFIMPORT` | sweep | shared `ImportDialog`; the target dropdown appears only with 2+ objects |
| `common.rs` | Missing prerequisite (titled with the pressed button) | the road-job commands of `ROAD_NEEDS` / `SHEET_NEEDS`, `RD_CORREDIT` on a selected road with no corridor | workflow pass batch 4, 2026-11-30 | one text (`<What> first: <ribbon path>.`) and **<Button>…** / Cancel; the button dispatches the bare prerequisite, which opens its own dialog and never a pick (`NEEDS_BUTTON`); `needs_hunt.rs` tests |
| `surface_objects.rs` | Drawing objects | `RD_SURFADDOBJ` | sweep | |
| `prof_view_style.rs` | Profile view style | `RD_PROFVIEWSTYLE` | direct | `the_dialog_dispatches_the_typed_line_and_picks_nothing`, `cancel_at_each_step_writes_nothing`, `refusals_change_nothing` |
| `prof_view_batch.rs` | Profile views (batch) | `RD_PROFVIEWBATCH` | direct | bare needs an alignment with a profile; `dialog_lists_alignments_with_profiles_all_ticked`, `dialog_unticks_reopens_and_refuses`, `dialog_pages_keep_their_ticks`. OK moves to its corner pick; the corner dispatches with `AT=` |
| `sections.rs` | Surface to surface volume | `RD_SURFVOLUME` | sweep | |
| `sections.rs` | Material quantities | `RD_QUANTITIES` | sweep; new layout 2026-11-25 | Alignment, Sample line group, Corridor; typed syntax moved to HELP |
| `sections.rs` | Volume Table / Earthwork Volumes / Mass Haul | `RD_VOLUMES`, `RD_VOLUMETABLE`, `RD_MASSHAUL` | sweep | `RD_VOLUMES` bare; the table and mass haul variants are direct-tested in sections.rs; new layout 2026-11-25: one line, Pick Corner before a pick, mass haul factors under Options |
| `plan_production.rs` | Create View Frames | `RD_VIEWFRAMES` | direct; new layout 2026-11-25 | Alignment, Name, sheet; Options: profile, overlap, snap, stations. `dialogs_dispatch_typed_lines`: OK dispatches the typed line, no pick after; a bad value reopens with the reason |
| `plan_production.rs` | Delete View Frames | `RD_VIEWFRAMES DELETE` | direct | `dialogs_dispatch_typed_lines`: the dialog is the confirm and names the layouts and profile views that go |
| `plan_production.rs` | Create Sheets | `RD_SHEETS` | direct; new layout 2026-11-25 | Options: prefix. `dialogs_dispatch_typed_lines`: a group with sheets says they are replaced and dispatches REBUILD |
| `rme_export.rs` | Export to RME | `RD_RMEEXPORT` | direct | rme_export.rs tests: layer rows with remembered items, paging over 10, nothing typed reopens with the reason; Export writes the file itself and dispatches `RD_RMEEXPORT LAST` (a report, no pick, no dialog); the sweep's drawing is empty, so bare refuses before the dialog |
| `datarefs.rs` | Data Reference | `RD_DATAREF` | direct | `the_dialog_picks_project_kind_and_object_and_dispatches_add`: two pages (source project and kind, then the object and its name here); a project with none of that kind reopens page one with the reason; OK dispatches `RD_DATAREF ADD …`, no pick; the sweep's single project has no other project, so bare refuses before the dialog |
| `sections.rs` | Sample Lines | `RD_SAMPLELINES` | sweep; new layout 2026-11-25 | Alignment, Name, tangent increment and swaths; Options: all/curve/spiral increments, From/To, geometry points, Add/Delete (Text: blank keeps a default) |
| `sections.rs` | Section Views | `RD_SECTIONVIEWS` | sweep; new layout 2026-11-25 | Pick Corner (was Draw) before the corner pick; group, views per row, exaggeration; Options: the grids |
| `forms.rs` | The bare-button dialogs (one paged dialog: network, part, values; site, parcel; traverse; IDF) | `RD_STRUCTADD`, `RD_PIPEADD`, `RD_PIPEDEL`, `RD_PIPEEDIT`, `RD_STRUCTEDIT`, `RD_PIPEDRAW`, `RD_PIPEFLOW`, `RD_PIPECATCH`, `RD_WATERRUN`, `RD_WATERDEMAND`, `RD_WATERSOURCE`, `RD_WATERFIT`, `RD_WATERLOWER`, `RD_PARCELTABLE`, `RD_PARCELDELETE`, `RD_PARCELEDIT`, `RD_TRAVDELETE`, `RD_TRAVPOINTS`, `RD_IDF` | direct (and the sweep for `RD_IDF`) | the button dispatches the typed line, never a pick, except Add Structure, whose dialog owns its pick; a refusal reopens the page with the reason and the values kept; `forms_tests.rs` |
| `sample_edit.rs` | Edit Sample Line Group (group list) | `RD_SLEDIT` | direct | sample_edit.rs tests; skipped with one group |
| `sample_edit.rs` | Sample Line Group '<name>' | `RD_SLEDIT` | direct | sample_edit.rs tests |
| `section_project.rs` | Project objects to section views | `RD_SECTIONPROJECT` | direct | bare needs section views; `dialog_dispatches_the_typed_line`, `dialog_pick_keeps_the_line_for_the_picks` |
| `polysection.rs` | Polyline Section | `RD_POLYSECTION` | sweep | |
| `surface.rs` | Create surface | `RD_SURFCREATE` | sweep; new layout 2026-11-25 | point groups as ticks (none: all points), Name, Options: the two limits as Number fields |
| `surface.rs` | Surface labels | `RD_SURFLABEL` | sweep | |
| `surface.rs` | Extract objects | `RD_SURFEXTRACT` | sweep | |
| `surface.rs` | Draw surfaces | `RD_SURFDRAW` | sweep | |
| `surface.rs` | Surface style (surface step) | `RD_SURFSTYLE` | sweep | step 1 of 2 |
| `surface.rs` | Surface style (style step) | `RD_SURFSTYLE` | sweep | step 2; blanks and sentinels kept on refusal |
| `surface.rs` | Analysis legend | `RD_SURFLEGEND` | sweep | |
| `surface.rs` | Surface edits | `RD_SURFEDITS` | sweep | |
| `surface.rs` | Surface boundaries | `RD_SURFBOUNDARY` | sweep | |
| `project_io.rs` | Project | `RD_PROJECT` | sweep; new layout 2026-11-25 | already one line, open or new; no change needed |
| `project_io.rs` | Draw the project? | `RD_PROJECT` (the Project dialog's second step) | workflow pass batch 7 (B17b) | the Project dialog's own next dialog when Open chooses an existing project that holds objects and the drawing shows no Civil object; a tick per kind held, all on; **Draw** dispatches `RD_PROJECT <name> DRAW=<kinds>` (no pick, no dialog), **Not Now** `RD_PROJECT <name>`; `working_hunt.rs` tests |
| `landxml_pick.rs` | Import LandXML | `RD_LANDXMLIMPORT` | direct | only `PICK <file>` (the ribbon's file dialog) opens it; lists the file, writes nothing; `the_button_lists_the_file_all_ticked_and_writes_nothing`, `all_none_and_the_profiles_tick`, `pages_keep_their_ticks`. OK dispatches the typed form (`ONLY=`/`KINDS=`), which opens no dialog and asks no pick |
| `project_io.rs` | Coordinate System | `RD_COORDSYS` | sweep | System list (files, fits, search matches 12 a page) and Search box; a new search or a `Show matches` row shows the dialog again, a chosen row dispatches `EPSG=<code>`; `coord_pick.rs` tests |
| `label_size.rs` | Label Size | `RD_LABELSIZE` | sweep | factor and an action (set, bigger, smaller, reset); OK dispatches the typed form |
| `grip_style.rs` | Grip Style | `RD_GRIPSTYLE` | new 2026-11-26 | size (Number) and three colour choices, Reset tick; OK dispatches the typed form |
| `surface_edit.rs` | Surface point groups | `RD_SURFADDGROUP` | sweep | |
| `surface_edit.rs` | Smooth surface | `RD_SURFSMOOTH` | sweep | |
| `surface_edit.rs` | Raise / lower surface | `RD_SURFRAISE` | sweep | |
| `surface_edit.rs` | Point elevation | `RD_SURFPTELEV` | sweep | |
| `surface_edit.rs` | Simplify surface | `RD_SURFSIMPLIFY` | sweep | |
| `surface_edit.rs` | Minimize flat areas | `RD_SURFFLAT` | sweep | |
| `surface_edit.rs` | Paste surface | `RD_SURFPASTE` | sweep | |
| `surface_edit.rs` | Add surface point | `RD_SURFADDPT` | sweep | |
| `surface_edit.rs` | Add breaklines | `RD_SURFBREAK` | sweep | |
| `surface_edit.rs` | Add contours | `RD_SURFCONTOUR` | sweep | |
| `alignment_bestfit.rs` | Best-fit alignment | `RD_ALIGNBESTFIT` | sweep | |
| `align_ticks.rs` | Draw Alignments / Remove Alignments from Drawing | `RD_ALIGNDRAW`, `RD_ALIGNUNDRAW` | sweep | `align_ticks.rs` tests; `RD_ALIGNUNDRAW` bare refuses in the sweep project (nothing drawn) |
| `alignment.rs` | Station/offset labels | `RD_STAOFFLABEL` | sweep | |
| `alignment.rs` | Geometry tables | `RD_ALIGNTABLE` | sweep | |
| `alignment.rs` | Lay out alignment | `RD_ALIGNLAYOUT` | sweep; new layout 2026-11-25 | one help line (pick follows), Name, Radius, Spiral length; Options: Start station |
| `alignment.rs` | Create alignment from objects | `RD_ALIGNDEFINE` | sweep; new layout 2026-11-25 | Pick Objects moves to its own object picks; Options: Start station, delete sources |
| `alignment.rs` | PI table of '<name>' | `RD_ALIGNEDIT` | direct | typed-only command; `align_edit_dialog_shows_the_pi_table` and the PI-table tests |
| `alignment.rs` | Elements of '<name>' | `RD_ALIGNELEMENTS` | direct | typed-only command; direct element-table tests |
| `alignment.rs` | Stations & equations | `RD_ALIGNSTATION` | sweep | |
| `alignment.rs` | Design speeds | `RD_ALIGNSPEED` | sweep | |
| `alignment.rs` | PI tool dialog (title per tool) | `RD_PIINSERT`, `RD_PIDELETE`, `RD_PIMOVE`, `RD_PICURVE` | sweep | `RD_PICURVE` bare; the other three direct-tested in alignment.rs |
| `sight.rs` | Sight distance | `RD_SIGHTDIST` | sweep | |
| `alignment_edit.rs` | PI curve | `RD_PICURVE` | sweep | |
| `alignment_edit.rs` | Offset alignment | `RD_ALIGNOFFSET` | sweep | |
| `alignment_edit.rs` | Add widening | `RD_ALIGNWIDEN` | direct | the bare command starts with a pick; direct widening dialog tests |
| `alignment_edit.rs` | Alignment labels | `RD_ALIGNLABELS` | sweep | numbers are Text and stored as typed: a value the typed apply refuses (blank, junk, below its minimum) reopens with it kept (was reset to the stored value) |
| `alignment_edit.rs` | Alignment type | `RD_ALIGNTYPE` | sweep | |
| `alignment_edit.rs` | Curb return | `RD_CURBRETURN` | sweep | |
| `alignment_edit.rs` | Split alignment | `RD_ALIGNSPLIT` | sweep | |
| `alignment_edit.rs` | Join alignments | `RD_ALIGNJOIN` | direct | the bare command starts with a pick; direct join dialog tests |
| `alignment_edit.rs` | Connected alignment | `RD_ALIGNCONNECT` | sweep | defaults refuse (blank R) and keep the values; OK with stations moves to its own picks |
| `alignment_edit.rs` | Rename alignment | `RD_ALIGNRENAME` | sweep | |
| `alignment_edit.rs` | Delete alignments | `RD_ALIGNDELETE` | sweep | tick list, all unticked: defaults refuse (nothing ticked); kept. A typed filter reopens the list first. Second step confirms; its Delete dispatches `NAMES=`; direct `align_delete_dialog*` tests |
| `undraw.rs` | Remove <noun> from drawing | `RD_SURFUNDRAW`, `RD_CORRUNDRAW` | direct | `undraw_dialog_dispatches_the_chosen_name`, `align_undraw_erases_only_its_plan_drawing`; the sweep project draws nothing, so bare refuses there |
| `profile.rs` | Surface profile | `RD_PROFILESURF` | sweep; new layout 2026-11-25 | Alignment, Surface, Name; Options: Offset as a Number field |
| `profile.rs` | Profile view | `RD_PROFILEVIEW` | sweep; new layout 2026-11-25 | Pick Corner moves to its corner pick; the corner dispatches with `AT=`; exaggeration and grids as Number fields, the rest under Options with the bands as ticks |
| `profile.rs` | Profile view (page one: the alignment) | `RD_PROFILEVIEW` | sweep | with several alignments; Next opens the page above; `profile_view_dialog_profile_ticks` |
| `profile.rs` | Project objects to profile view | `RD_PROFILEPROJECT` | sweep | |
| `profile.rs` | Design Profile by PVIs | `RD_PVI` | direct | bare needs the alignment; direct PVI dialog tests |
| `profile.rs` | Vertical curve | `RD_PVICURVE` | direct | bare needs the alignment/PVI; direct PviCurveDialog tests |
| `profile.rs` | PVI table / Apply PVI table | `RD_PROFEDIT`, `RD_PROFAPPLY` | direct | `ProfilePickDialog`; direct profile-table tests |
| `profile.rs` | PVI table of '<profile>' ('<alignment>') | `RD_PROFEDIT`, `RD_PROFAPPLY` | direct | `ProfEditDialog`; direct table tests |
| `profile.rs` | Copy profile | `RD_PROFCOPY` | sweep | |
| `profile.rs` | Raise / lower profile | `RD_PROFRAISE` | sweep | |
| `profile.rs` | Offset profile | `RD_PROFOFFSET` | sweep | |
| `profile.rs` | Superimpose profile | `RD_PROFSUPERIMPOSE` | sweep | |
| `profile.rs` | Profile Labels | `RD_PROFLABELS` | sweep | |
| `profile.rs` | Profile Check | `RD_PROFCHECK` | sweep | |
| `profile.rs` | Profile Designer | `RD_PROFILEDESIGN` | sweep | |
| `assembly_insert.rs` | Insert Assembly | `RD_ASSEMBLYINSERT` | sweep | northing/easting are Text (were `Number`s, which the host parses and falls back to the default): a bad `AT=` is refused by the typed parser and kept; needs the assembly copy the fixture saves |
| `imagery.rs` | Aerial Imagery | `RD_IMAGERY` | sweep | source list marks keyed sources; "pick two corners" closes the dialog and takes both corners in the same command, then dispatches `BOX=` |
| `imagery_adjust.rs` | Adjust Picture Position | `RD_IMAGERYADJUST` | new 2026-11-25 | picture, how (pick pairs / type / reset), move east and north, turn, scale as Number fields; "pick" closes the dialog and takes the pairs in the same command, then dispatches `FROM= TO=`; another picture chosen with Type reopens with its values; scale out of 0.5–2 reopens with the reason |
| `terrain.rs` | Online Terrain | `RD_TERRAIN` | sweep | the line always carries `SOURCE=` (a bare `RD_TERRAIN` would reopen the dialog); "pick two corners" as `RD_IMAGERY`; "Make" lists the project's points surfaces for `POINTS=` |
| `las_import.rs` | Point Cloud Surface (LAS/LAZ) | `RD_LASIMPORT` | sweep | file picker for `.las`/`.laz`; the line ends with `FILE=<path>` (the path may hold spaces) and is read back with the typed parser, so a path with a word that reads as an option is refused; "pick two corners" asks here, then dispatches `BOX=` first (as `RD_TERRAIN`); "Header only" dispatches `INFO` and ignores the other fields |
| `points.rs` | Stakeout report | `RD_STAKEOUT` | sweep | |
| `points.rs` | Point Table | `RD_POINTTABLE` | sweep | |
| `list_dialog.rs` | List Points (read-only table, batch 14) | `RD_POINTLIST` | sweep | `list_dialog.rs` and `batch14_hunt.rs` tests; Close and Cancel both end it |
| `list_dialog.rs` | List Profiles (read-only tables, batch 14) | `RD_PROFILELIST` | sweep | `list_dialog.rs` and `batch14_hunt.rs` tests; Close and Cancel both end it |
| `points.rs` | Export Points | `RD_POINTEXPORT` | sweep | |
| `points.rs` | Import points (file step) | `RD_POINTIMPORT` | sweep; new layout 2026-11-25 | step 1 of 2, Next; blank file refused and kept |
| `points.rs` | Import points (preview step) | `RD_POINTIMPORT` | direct; new layout 2026-11-25 | step 2 needs a readable file; group and surface, Options: layer; direct import tests in points.rs |
| `points.rs` | Description key (list) | `RD_DESCKEY` | sweep | multi-step, walked |
| `points.rs` | Description key (edit) | `RD_DESCKEY` | sweep | |
| `points.rs` | Description key (new) | `RD_DESCKEY` | sweep | |
| `points.rs` | Point style (pick) | `RD_POINTSTYLE` | sweep | step 1 |
| `points.rs` | Point style (form) | `RD_POINTSTYLE` | sweep | step 2 |
| `points.rs` | Point group (pick) | `RD_POINTGROUP` | sweep | step 1 |
| `points.rs` | Point group (existing) | `RD_POINTGROUP` | sweep | step 2 |
| `points.rs` | Point group (new) | `RD_POINTGROUP` | sweep | step 2 (new) |
| `points.rs` | Add points | `RD_POINTADD` | sweep | |
| `points.rs` | Points along an alignment | `RD_POINTALIGN` | sweep | |
| `points.rs` | Points from a surface | `RD_POINTSURF` | sweep | |
| `points.rs` | Interpolate points | `RD_POINTINTERP` | sweep | |
| `points.rs` | Points at a slope | `RD_POINTSLOPE` | sweep | |
| `points.rs` | Intersection points | `RD_POINTINT` | sweep | |
| `points.rs` | Points from a corridor | `RD_POINTCORRIDOR` | sweep | |
| `points.rs` | Edit points | `RD_POINTEDIT` | sweep | |
| `points.rs` | Move points | `RD_POINTMOVE` | sweep | |
| `points.rs` | Delete points | `RD_POINTDEL` | sweep | |
| `points.rs` | Renumber points | `RD_POINTRENUMBER` | sweep | |
| `points.rs` | Lock points | `RD_POINTLOCK` | sweep | |

## Fixed in this hunt

- `RD_DITCHMARKS`' offset, `RD_ASSEMBLYINSERT`' northing/easting and the seven
  numbers of `RD_ALIGNLABELS` were `Number` controls. The host parses a
  `Number` itself: junk becomes the control's default and a value below `min`
  is applied clamped, so the dialog accepted values the typed command refuses,
  and a refusal reopened with the old value, not the one typed. They are
  `Text` now, checked by the command's own parser on OK, and the raw text is
  kept on a refusal. Tests:
  `the_dialog_takes_the_corridor_and_offset_and_dispatches`,
  `the_dialog_refuses_a_bad_point_and_keeps_it`,
  `label_number_fields_are_text_and_a_refused_value_is_kept`.
- `RD_ALIGNLABELS` stored only successfully parsed numbers; a refused value
  now stays in its field, as the other dialogs do.

## Open question (user)

- Execution-time refusals still close the dialog and report on the command
  line: a missing import file, a surface whose dependents block its delete, a
  pad with no balance, a surface with no flat triangle to fix, a raise range
  with no PVIs. Their checks live in the command body, after the dialog's
  values are dispatched; the dialog cannot see them without a pre-check.
  Should dialogs pre-check the cheap ones (the file exists, the surface has no
  dependents) and reopen with the message, or is the console message enough?

# Hunt 30: every dialog beside a window that can Save (#2492)

Run by `deepclaude2` on 2026-11-05, after #2476's superelevation/profile-table
race. Copies of TEST, Cad_Test and FP_CEPA only (the real projects are only
read). A real OCS ran on the test display (`--mcp`, isolated HOME/config, the
local plugin build), and `civil-editor --mcp` drove the alignment, profile,
superelevation and drainage windows on the same copies.

```
python -I tools/hunt_dialog_race.py target/debug/civil-editor <OCS AppImage> \
    target/debug/libcivil_plugin.so crates/civil_plugin/plugin.toml <work dir>
```

65 checks, exit 0, no window or OCS left. A corridor and a slot-bearing
assembly were made on the FP_CEPA copy (the user's projects have no composer
copy); nothing was installed.

## What the windows save

| Window | Writes |
|---|---|
| Alignment window (`RD_ALIGNWINDOW`; plan/profile/both, Rebuild as Tangent, Restore) | `align/<name>.json`, its design profile(s), and keeps `align/<name>.pi.csv` in step |
| Profile window (`RD_PROFWINDOW`) | `profile/<alignment>/<profile>.json` (and its `.pvi.csv` in step) |
| Superelevation window (`RD_SUPERWINDOW`) | `super/<alignment>.json` |
| Drainage window (`RD_DRAINAGE`) | `drainage/<alignment>.json` |
| Composer window (`RD_COMPOSER`) | library subassembly/assembly files, project copies, and a corridor's slot maps (only those fields; the region count is checked) |

## Each dialog and its result

"Re-read" means the dialog's OK dispatches a typed line that reads the project
when it runs, so the window's save is the input, not something the dialog
overwrites. Runtime checks from the hunt are marked ✓.

| Beside | Dialog (command) | What its OK writes | Result |
|---|---|---|---|
| Alignment window | PI table (`RD_ALIGNEDIT`) | `align/<name>.pi.csv` from its open rows, then `RD_ALIGNREDRAW` writes the alignment | **Fixed**: fingerprint at open, re-read at OK, `EXPECT=` on the line ✓ (Hunt 30) |
| Alignment window | Element grid (`RD_ALIGNELEMENTS`) | the same PI-table path | **Fixed**: as the PI table ✓ |
| Alignment window | Stations & equations (`RD_ALIGNSTATION`) | dispatches relative `S=`/`EQ=`/`DEL=` edits | Re-read: the window's saved geometry stays ✓ |
| Alignment window | Design speeds (`RD_ALIGNSPEED`) | dispatches station/speed rows | Re-read: geometry stays ✓ |
| Alignment window | Alignment type (`RD_ALIGNTYPE`) | typed `TYPE=`, reads the alignment then sets its kind | Re-read |
| Alignment window | Add widening (`RD_ALIGNWIDEN`) | typed widening, reads the alignment | Re-read |
| Alignment window | Join alignments (`RD_ALIGNJOIN`) | typed names, reads both at execution | Re-read |
| Alignment window | Split alignment (`RD_ALIGNSPLIT`) | typed station, reads at execution | Re-read |
| Alignment window | Rename alignment (`RD_ALIGNRENAME`) | typed old/new, reads at execution | Re-read |
| Alignment window | Delete alignment (`RD_ALIGNDELETE`) | typed name, deletes by name | Re-read |
| Alignment window | PI tools (`RD_PIINSERT`, `RD_PIDELETE`, `RD_PIMOVE`, `RD_PICURVE`) | dialog → picks → one typed `AT=` line | Re-read at execution (a pick's preview is stale, the applied line is not) |
| Alignment window | Add Line or Arc (`RD_ALIGNADD`) | typed handle; reads the alignment at execution | Re-read |
| Alignment window | Define/Layout/Best fit/From corridor/Offset/Curb return/Connect | create a new alignment (Define may replace a named one from its picked entities) | Not stale rows; no dialog snapshot is written over a Save |
| Alignment window | Alignment labels (`RD_ALIGNLABELS`) | `labels/<name>.labels.json` | Own file: the alignment is untouched ✓ |
| Alignment window | Station/offset labels (`RD_STAOFFLABEL`) | `labels/<name>.staoff.json` | Own file |
| Alignment window | Geometry tables (`RD_ALIGNTABLE`) | `tables/<name>.json` | Own file: the alignment is untouched ✓ |
| Alignment window | Draw/inquiry/report commands (`RD_ALIGNDRAW`, `RD_ALIGNINQ`, `RD_ALIGNREPORT`, `RD_SIGHTDIST`) | drawing or console only | No project write |
| Profile window | PVI table (`RD_PROFEDIT`) | `.pvi.csv` from its open rows, then `RD_PROFAPPLY` | **Fixed in #2476**, re-checked ✓ |
| Profile window | Profile elements (`RD_PROFELEMENTS`) | a typed `PVI=<n> L=`/`K=` curve edit | Re-read: the window's added PVI stays ✓ |
| Profile window | Raise/lower (`RD_PROFRAISE`) | typed `DZ=` delta | Re-read: the window's added PVI stays ✓ |
| Profile window | PVI insert/delete/move/curve (`RD_PVIINSERT`, `RD_PVIDELETE`, `RD_PVIMOVE`, `RD_PVICURVE`) | typed `AT=`/`PVI=` lines | Re-read |
| Profile window | Copy/Offset/Superimpose/Layout/Best fit/Quick/Surface profile | create a new profile; a taken name is refused | Not stale rows |
| Profile window | Profile Designer (`RD_PROFILEDESIGN`), Profile import (`RD_PROFIMPORT`) | replace a same-name profile from their own design parameters / file | Deliberate replace by name; the target's old content is not the dialog's rows (listed) |
| Profile window | Profile labels (`RD_PROFLABELS`) | `profilelabels.json` | Own file: the profile is untouched ✓ |
| Profile window | Profile view style (`RD_PROFVIEWSTYLE`) | `profileviews.json` | Own file; no window writes it |
| Profile window | Profile check (`RD_PROFCHECK`), reports | console/report files | No project write |
| Superelevation window | Superelevation table (`RD_SUPEREDIT`) | `super/<alignment>.csv` from its open rows, then `RD_SUPERAPPLY` | **Fixed in #2476**, re-checked ✓ |
| Superelevation window | Superelevation (`RD_SUPERELEV`) | recomputes at execution; `save_super` keeps the stored overrides and balance plan | Re-read; the window's overrides survive ✓ |
| Superelevation window | Rail cant (`RD_RAILCANT`) | `rail/<alignment>.json` | Own file; no window writes it |
| Superelevation window | Draw view (`RD_SUPERVIEW`) | drawing only | No project write |
| Drainage window | Ditch marks (`RD_DITCHMARKS`) | drawing only ("nothing is saved in the project") | No project write ✓ |
| Drainage window | — | no plugin dialog writes `drainage/<alignment>.json`; only the window's Save does | No dialog race |
| Composer (Corridor tab) | Corridor (`RD_CORRIDOR`) | typed line; reads the corridor and keeps every setting the line leaves out, slot maps included | Re-read; the composer's slot map survives ✓ |
| Composer (Corridor tab) | Corridor surface (`RD_CORRIDORSURF`) | a surface file (`surface/<name>.json`) | Does not write the corridor ✓ |
| Composer (Corridor tab) | Delete/restore/rename corridor | typed lines; restore refuses an existing name | Re-read / no overwrite |
| Composer | Insert Assembly (`RD_ASSEMBLYINSERT`) | reads the library; draws | No library or project write |
| Composer | Import Polylines (`RD_COMPOSERPLINES`) | request/reply files outside the project | No project data |

## Found and fixed

1. **`RD_ALIGNEDIT` and `RD_ALIGNELEMENTS` could undo the alignment window's
   Save.** Their rows come from the alignment at open. OK wrote those rows to
   `align/<name>.pi.csv` and dispatched `RD_ALIGNREDRAW`, which rebuilds the
   alignment from the CSV. A Save (or Restore) from the alignment window while
   the dialog waited was written, then replaced by the dialog's older rows —
   the prof table's race from #2476, one file group over. Now each dialog
   captures the FNV-1a 64 fingerprint of `align/<name>.json` at open and, at
   OK, re-reads the alignment first: if it changed, nothing is written, the
   dialog stays open on the current rows and says why. OK's line carries the
   new fingerprint as `EXPECT=`, and `RD_ALIGNREDRAW` refuses a line whose
   alignment changed again between the check and the run. The tests are
   `a_pi_table_dialog_does_not_apply_rows_over_a_change_made_meanwhile` and
   `an_element_grid_does_not_apply_rows_over_a_change_made_meanwhile`; the
   hunt drives the same line with a stale and a current fingerprint.

## Checked and fine

- Every other dialog's OK dispatches a typed command that reads the project at
  execution. `RD_ALIGNSPEED` and `RD_ALIGNSTATION` after the window's Save
  changed only what they set (their geometry stayed, ✓); `RD_PROFRAISE` and
  `RD_PROFELEMENTS` kept the profile window's added PVI (✓); `RD_CORRIDOR`'s
  update line kept a slot map the composer would have saved (✓) and
  `RD_CORRIDORSURF` left the corridor file alone (✓).
- Label, table and profile-view files are never written by a window: the
  alignment and profile files stayed byte for byte while `RD_ALIGNLABELS` and
  `RD_ALIGNTABLE` wrote theirs (✓), and `RD_PROFLABELS` wrote
  `profilelabels.json` without touching the profile (✓).
- `RD_DITCHMARKS` wrote no project file at all (✓); the super/ditch commands
  made no drainage file (✓); `RD_SUPERELEV` changed its settings and kept the
  super window's overrides (✓).

## Listed (a user choice, or not changed)

- ~~**A hand-edited table applied with the plain typed form**
  (`RD_ALIGNREDRAW` without `EXPECT=`) can still apply a table older than the
  alignment.~~ **Fixed in Hunt 33 (#2498):** a table older than the alignment
  is now refused by the plain form, as `RD_PROFAPPLY`/`RD_SUPERAPPLY` already
  did; a hand edit written after the alignment still applies. See the Hunt 33
  section below.
- **`RD_PROFILEDESIGN` and `RD_PROFIMPORT` replace a same-name profile by
  design.** The profile window's Save of that name is replaced by the new
  design/import. This is a replace by name from the dialog's own input, not the
  stale-rows race; guarding it would refuse a designer save whenever the
  window touched the profile first.
- **Two drainage windows on one alignment** can still overwrite each other:
  its Save refuses an unreadable file, not one changed behind it. That is a
  window-vs-window case (the drainage file has no plugin dialog writer), out of
  this hunt's scope.
- **Stale references, not overwrites:** a station-equation `DEL=<n>`, a speed
  row or a profile curve number is applied by the typed command to the current
  data, so after a change it can name a different row (it refuses or edits that
  row). No saved geometry or profile is thrown away.

# Hunt 33: table CSVs left behind (#2498)

Run by `deepclaude2` on 2026-11-05, after Hunts 28 and 30. Each table dialog
writes its CSV at **OK** and then dispatches the apply. When a window Save
made the apply refuse (`EXPECT=`), that CSV stayed on disk: a later bare
apply read it as a hand edit and applied the dialog's old rows over the Save,
and a reopened dialog showed them as pending. The alignment window's Save
also leaves an edited PI table in place (Hunt 30), so that table could be
applied later over the Save too.

```
python -I tools/hunt_stale_tables.py target/debug/civil-editor <OCS AppImage> \
    target/debug/libcivil_plugin.so crates/civil_plugin/plugin.toml <work dir>
```

94 checks, exit 0, no window or OCS left. Copies of TEST, Cad_Test and FP_CEPA
only; the windows ran on the test display; nothing was installed.

## Each table and its result

The dialog's OK line now carries `TABLE=<fingerprint of the file it wrote>`,
next to `EXPECT=<fingerprint of the source it read>`. When the apply refuses
because the source changed, it removes the table file only while the file is
still exactly that write; a file edited since is kept, and the message says
so. The plain typed apply (no `EXPECT=`) refuses a table older than its data,
as `RD_PROFAPPLY` and `RD_SUPERAPPLY` already did.

| Table | Dialog → apply | Result |
|---|---|---|
| Alignment PI table (`align/<name>.pi.csv`) | `RD_ALIGNEDIT`, `RD_ALIGNELEMENTS` → `RD_ALIGNREDRAW` | **Fixed**: `TABLE=`/removal; the plain form refuses a stale table; the dialogs show the current rows for a table older than the alignment (the cells are checked by the plugin's tests, since the host cannot read a plugin dialog's grid) ✓ files |
| Profile PVI table (`profile/<alignment>/<profile>.pvi.csv`) | `RD_PROFEDIT` → `RD_PROFAPPLY` | **Fixed**: `TABLE=`/removal; its "older than the profile" refusal was already there and is re-checked ✓ |
| Superelevation table (`super/<alignment>.csv`) | `RD_SUPEREDIT` → `RD_SUPERAPPLY` | **Fixed**: `TABLE=`/removal; its "older than the alignment or its superelevation" refusal was already there and is re-checked ✓ |

## What the hunt checks

For each of the three tables, on the project copies:

- A pending table written before the alignment/profile/superelevation window's
  Save stays where it was (the window leaves it), and the plain apply refuses
  it while it is older than the saved data; the data is untouched.
- Making the same file newer than the data (a hand edit made after the Save)
  applies it: the deliberate path still works.
- A second Save after the dialog opened, then the dialog's open-time file
  written back and its `EXPECT=`/`TABLE=` line run: refused, the window's Save
  stays, the file the dialog wrote is **removed**, and a later bare apply
  applies nothing (a plain redraw for the alignment; no table file to read for
  the profile and superelevation).
- A file edited after the dialog wrote it is kept by the refusal (its bytes no
  longer match `TABLE=`), and the message says "edited since".
- The dialog reopens without error after the removal; its cells are checked
  by the plugin's tests.

## Tests

- `a_refused_dialog_line_removes_the_table_it_wrote`,
  `a_pi_table_older_than_the_alignment_is_refused`,
  `a_stale_pi_table_opens_with_the_current_rows`,
  `a_stale_pi_table_opens_the_current_elements` (`commands/alignment.rs`).
- `a_refused_pvi_dialog_line_removes_the_table_it_wrote` (`commands/profile.rs`).
- `a_refused_super_dialog_line_removes_the_table_it_wrote` (`commands/corridor.rs`).
- `table_dialog_fingerprints_are_standard_and_split_off`,
  `a_refused_dialog_line_removes_only_its_own_table_file`
  (`commands/common.rs`). `cargo check` and `cargo test --workspace` both 0.

## Listed (a user choice)

- **The dialog's edit is removed with its file** when the apply is refused:
  the rows typed in the dialog are lost, and the user reopens the table for
  the current rows and types them again. Keeping the file would leave exactly
  the stale-row overwrite this hunt fixes; a reopened dialog would show it as
  pending. (A file the user edited after the dialog wrote it is kept, so a
  deliberate hand edit is never deleted.) See `user-choices.md`, Dialogs.
- **The plain form now refuses a table older than its data** for alignments
  too. A user who edits a table in a spreadsheet and, after saving the
  alignment from a window, expects the old table to apply gets a refusal that
  names `RD_ALIGNEDIT`; the same edit made after the save applies.
