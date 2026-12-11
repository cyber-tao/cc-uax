#!/usr/bin/env python3
import unittest

import ue_tables as g


class FakeTree:
    """In-memory stand-in for SourceTree: grep returns every source file."""

    def __init__(self, files, ref="origin/5.8"):
        self.files = files
        self.ref = ref

    def read(self, path):
        return self.files.get(path)

    def grep_files(self, pattern):
        return sorted(path for path in self.files if path.endswith(g.SOURCE_SUFFIXES))

    def read_many(self, paths):
        pass


def parse(header, files=None, path="A/Public/X.h", name=None):
    tree = FakeTree(dict({path: header}, **(files or {})))
    text = g.strip_comments(header)
    _, open_index, close_index = g.find_enum(text, 0, len(text), name)
    return g.parse_enum_body(tree, path, text, open_index, close_index)


def enum(*entries):
    return g.ParsedEnum(entries=list(entries))


RELEASES = ((5, 0), (5, 1), (5, 2))


def merge(per_release, latest_name="LatestVersion", excluded=frozenset()):
    return g.merge_releases("FX", per_release, RELEASES, latest_name, excluded)


class StripCommentsTests(unittest.TestCase):
    def test_removes_comments_and_keeps_lines(self):
        text = "a // x\n/* b\n c */ d"
        stripped = g.strip_comments(text)
        self.assertEqual(stripped.count("\n"), text.count("\n"))
        self.assertNotIn("x", stripped)
        self.assertNotIn("b", stripped)
        self.assertIn("d", stripped)

    def test_keeps_comment_markers_inside_strings(self):
        self.assertIn('"//not a comment"', g.strip_comments('TEXT("//not a comment")'))

    def test_unterminated_block_comment_is_an_error(self):
        with self.assertRaises(g.ExtractError):
            g.strip_comments("/* never closed")


class EnumParsingTests(unittest.TestCase):
    def test_implicit_explicit_and_minus_one_values(self):
        parsed = parse(
            """
            struct FX {
                enum Type {
                    Before = 0, // first
                    A,
                    B = 5,
                    C,
                    VersionPlusOne,
                    LatestVersion = VersionPlusOne - 1
                };
            };
            """
        )
        self.assertEqual(
            parsed.entries,
            [("Before", 0), ("A", 1), ("B", 5), ("C", 6), ("VersionPlusOne", 7), ("LatestVersion", 6)],
        )

    def test_hex_values(self):
        parsed = parse("enum EExprToken : uint8 { EX_A = 0x1C, EX_B, EX_C = 0XfF, EX_Max = 0x100 };")
        self.assertEqual(
            parsed.entries, [("EX_A", 0x1C), ("EX_B", 0x1D), ("EX_C", 0xFF), ("EX_Max", 0x100)]
        )

    def test_named_enum_class_with_underlying_type(self):
        parsed = parse(
            "enum class Other { Z };\n"
            "enum class EV : uint32 { INITIAL = 1000, NEXT, AUTOMATIC_PLUS_ONE, "
            "AUTOMATIC = AUTOMATIC_PLUS_ONE - 1 };",
            name="EV",
        )
        self.assertEqual(parsed.value_of("NEXT"), 1001)
        self.assertEqual(parsed.value_of("AUTOMATIC"), 1001)

    def test_unsupported_expression_is_an_error(self):
        with self.assertRaisesRegex(g.ExtractError, "unsupported enumerator expression"):
            parse("enum Type { A = 1 << 2 };")

    def test_unknown_reference_is_an_error(self):
        with self.assertRaisesRegex(g.ExtractError, "unsupported enumerator expression"):
            parse("enum Type { A = Missing - 1 };")

    def test_duplicate_enumerator_is_an_error(self):
        with self.assertRaisesRegex(g.ExtractError, "duplicate enumerator"):
            parse("enum Type { A, A };")

    def test_conditional_directive_inside_enum_is_an_error(self):
        with self.assertRaisesRegex(g.ExtractError, "unsupported directive"):
            parse("enum Type {\n A,\n#if WITH_EDITOR\n B,\n#endif\n};")


INL = """
#if defined(DEFINE_X_VERSIONS)
#define X_VERSION(Version, ID) Version,
#elif defined(CHECK_X_VERSIONS)
#define X_VERSION(Version, ID) static_assert(FX::Version == ID);
#endif

// Before any change
X_VERSION(BeforeCustomVersionWasAdded, 0)
X_VERSION(First, 1)
X_VERSION(Second, 2)
"""

HEADER_WITH_INL = """
struct FX {
    enum Type {
        #define DEFINE_X_VERSIONS
        #include "UObject/XVersions.inl"
        #undef DEFINE_X_VERSIONS
        VersionPlusOne,
        LatestVersion = VersionPlusOne - 1
    };
};
"""

INL_PATH = "Core/Public/UObject/XVersions.inl"
HEADER_PATH = "Core/Public/UObject/XVersion.h"


class InlExpansionTests(unittest.TestCase):
    def test_expands_macro_list_relative_to_an_ancestor(self):
        parsed = parse(HEADER_WITH_INL, files={INL_PATH: INL}, path=HEADER_PATH)
        self.assertEqual(parsed.value_of("Second"), 2)
        self.assertEqual(parsed.value_of("LatestVersion"), 2)

    def test_explicit_id_mismatch_is_an_error(self):
        bad = INL.replace("X_VERSION(Second, 2)", "X_VERSION(Second, 3)")
        with self.assertRaisesRegex(g.ExtractError, "declares ID 3"):
            parse(HEADER_WITH_INL, files={INL_PATH: bad}, path=HEADER_PATH)

    def test_conditional_between_invocations_is_an_error(self):
        bad = INL.replace("X_VERSION(Second, 2)", "#if FOO\nX_VERSION(Second, 2)\n#endif")
        with self.assertRaisesRegex(g.ExtractError, "unsupported directive"):
            parse(HEADER_WITH_INL, files={INL_PATH: bad}, path=HEADER_PATH)

    def test_unresolvable_include_is_an_error(self):
        with self.assertRaisesRegex(g.ExtractError, "cannot resolve"):
            parse(HEADER_WITH_INL, path=HEADER_PATH)


class DeclarationAndGuidTests(unittest.TestCase):
    def test_forward_declaration_is_not_a_definition(self):
        self.assertIsNone(g.find_declaration("struct FX;\nvoid f(FX&);", "FX"))

    def test_namespace_and_api_macro_forms(self):
        self.assertIsNotNone(g.find_declaration("namespace FX { enum Type { A }; }", "FX"))
        self.assertIsNotNone(g.find_declaration("struct CORE_API FX { enum Type { A }; };", "FX"))
        self.assertIsNone(g.find_declaration("struct FXY { };", "FX"))

    def test_qualified_and_in_body_guid_forms(self):
        qualified = "const FGuid FX::GUID(0x9C54D522, 0xA8264FBE, 0x94210746, 0x61B482D0);"
        self.assertEqual(
            g.find_guids(qualified, "FX", None),
            {(0x9C54D522, 0xA8264FBE, 0x94210746, 0x61B482D0)},
        )
        text = "struct FX { FX() : GUID{0xE21E1CAA, 0xAF47425E, 0x89BF6AD4, 0x4C44A8BB} {} };"
        body = g.find_declaration(text, "FX")
        self.assertEqual(
            g.find_guids(text, "FX", body), {(0xE21E1CAA, 0xAF47425E, 0x89BF6AD4, 0x4C44A8BB)}
        )

    def test_two_guids_in_one_declaration_are_an_error(self):
        header = (
            "struct FX { enum Type { A, LatestVersion = A };\n"
            "FX() : GUID(0x1, 0x2, 0x3, 0x4) {}\n"
            "static const FGuid Other; };\n"
            "const FGuid FX::GUID(0x5, 0x6, 0x7, 0x8);\n"
        )
        tree = FakeTree({"A/X.h": header})
        config = g.Config(
            releases=((5, 8),),
            file_versions=(),
            custom_versions=("FX",),
            expr_token=g.DEFAULT_CONFIG.expr_token,
        )
        with self.assertRaisesRegex(g.ExtractError, "expected one GUID for FX, found 2"):
            g.extract_custom_versions(tree, config)


def native_structs(text):
    tree = FakeTree({"A/Public/X.h": text})
    return g.extract_native_serializer_structs(tree)


def traits(name, entries, template="template<>"):
    return (
        "%s struct TStructOpsTypeTraits<%s> : public TStructOpsTypeTraitsBase2<%s>\n"
        "{\n    enum\n    {\n%s\n    };\n};\n" % (template, name, name, entries)
    )


class NativeStructTests(unittest.TestCase):
    def test_literal_true_is_counted(self):
        names, warnings = native_structs(traits("FFontCharacter", "WithSerializer = true,"))
        self.assertEqual((names, warnings), ({"FontCharacter"}, []))

    def test_structured_serializer_is_counted(self):
        names, _ = native_structs(traits("FThing", "WithStructuredSerializer = true,"))
        self.assertEqual(names, {"Thing"})

    def test_false_is_not_counted_and_does_not_warn(self):
        names, warnings = native_structs(
            traits("FThing", "WithSerializer = false,\n WithCopy = true")
        )
        self.assertEqual((names, warnings), (set(), []))

    def test_last_entry_without_a_comma_is_read(self):
        names, _ = native_structs(traits("FThing", "WithCopy = false, WithSerializer = true"))
        self.assertEqual(names, {"Thing"})

    def test_non_literal_value_warns_and_is_not_counted(self):
        names, warnings = native_structs(traits("FThing", "WithSerializer = WITH_EDITOR,"))
        self.assertEqual(names, set())
        self.assertEqual(len(warnings), 1)
        self.assertIn("FThing", warnings[0])
        self.assertIn("origin/5.8", warnings[0])
        self.assertIn("WITH_EDITOR", warnings[0])

    def test_commented_out_entry_is_not_counted(self):
        text = traits("FThing", "// WithSerializer = true,\n /* WithStructuredSerializer = true, */")
        self.assertEqual(native_structs(text), (set(), []))

    def test_specialization_for_a_non_f_type_is_ignored(self):
        names, warnings = native_structs(traits("UObjectThing", "WithSerializer = true,"))
        self.assertEqual((names, warnings), (set(), []))

    def test_forward_declaration_is_not_a_specialization(self):
        text = "template<> struct TStructOpsTypeTraits<FThing>;\n" + traits(
            "FOther", "WithSerializer = true,"
        )
        self.assertEqual(native_structs(text)[0], {"Other"})

    def test_rendered_list_is_sorted_and_unique(self):
        rendered = g.render_native_structs(g.DEFAULT_CONFIG, ["Zed", "Alpha", "Mid"])
        entries = [line.strip() for line in rendered.splitlines() if line.strip().startswith('"')]
        self.assertEqual(entries, ['"Alpha",', '"Mid",', '"Zed",'])


class BlueprintGeneratedClassTests(unittest.TestCase):
    def extract(self, files):
        return g.extract_blueprint_generated_classes(FakeTree(files))

    def test_transitive_subclasses_are_found_and_unrelated_classes_ignored(self):
        names = self.extract(
            {
                "A/Public/Base.h": "class ENGINE_API UBlueprintGeneratedClass : public UClass {};\n"
                "class UUnrelated : public UObject {};\n",
                "A/Public/Anim.h": "class ENGINE_API UAnimBlueprintGeneratedClass final : public UBlueprintGeneratedClass, public IThing {};\n",
                "B/Public/Deep.h": "class UDeepGeneratedClass : public UAnimBlueprintGeneratedClass\n{};\n"
                "class UOther : public UDeepGeneratedClassSibling {};\n",
            }
        )
        self.assertEqual(
            names,
            {"BlueprintGeneratedClass", "AnimBlueprintGeneratedClass", "DeepGeneratedClass"},
        )

    def test_commented_out_declaration_is_ignored(self):
        names = self.extract(
            {
                "A/Public/X.h": "// class UGhost : public UBlueprintGeneratedClass {};\n"
                "/* class UGhost2 : public UBlueprintGeneratedClass {}; */\n"
                "class UReal : public UBlueprintGeneratedClass {};\n",
            }
        )
        self.assertEqual(names, {"BlueprintGeneratedClass", "Real"})

    def test_rendered_list_is_sorted(self):
        rendered = g.render_blueprint_generated_classes(g.DEFAULT_CONFIG, ["Zed", "Alpha"])
        entries = [line.strip() for line in rendered.splitlines() if line.strip().startswith('"')]
        self.assertEqual(entries, ['"Alpha",', '"Zed",'])


class BatchReaderTests(unittest.TestCase):
    def test_two_blobs_are_parsed(self):
        data = (
            b"1111 blob 5\nhello\n"
            b"2222 blob 6\nwor\nld\n"
        )
        blobs = g.parse_cat_file_batch(data, ["r:a", "r:b"])
        self.assertEqual(blobs, {"r:a": b"hello", "r:b": b"wor\nld"})

    def test_missing_object_is_an_error(self):
        with self.assertRaises(g.ExtractError):
            g.parse_cat_file_batch(b"r:a missing\n", ["r:a"])

    def test_truncated_or_extra_output_is_an_error(self):
        with self.assertRaises(g.ExtractError):
            g.parse_cat_file_batch(b"1111 blob 9\nshort\n", ["r:a"])
        with self.assertRaises(g.ExtractError):
            g.parse_cat_file_batch(b"1111 blob 1\nx\n2222 blob 1\ny\n", ["r:a"])


class MergeTests(unittest.TestCase):
    def test_latest_per_release_and_absent_releases(self):
        merged = merge(
            [
                None,
                enum(("A", 0), ("LatestVersion", 0)),
                enum(("A", 0), ("B", 1), ("VersionPlusOne", 2), ("LatestVersion", 1)),
            ]
        )
        self.assertEqual(merged.latest_by_release, [-1, 0, 1])
        self.assertEqual(merged.latest_value, 1)
        self.assertEqual(merged.constants, [("A", 0), ("B", 1)])
        self.assertEqual(merged.warnings, [])

    def test_value_shift_is_an_error(self):
        with self.assertRaisesRegex(g.ExtractError, "FX::B is 1"):
            merge(
                [
                    enum(("B", 1), ("LatestVersion", 1)),
                    None,
                    enum(("A", 1), ("B", 2), ("LatestVersion", 2)),
                ]
            )

    def test_rename_keeps_newest_name_and_warns(self):
        merged = merge(
            [
                enum(("Old", 0), ("LatestVersion", 0)),
                enum(("Old", 0), ("LatestVersion", 0)),
                enum(("New", 0), ("LatestVersion", 0)),
            ]
        )
        self.assertEqual(merged.constants, [("New", 0)])
        self.assertEqual(len(merged.warnings), 1)
        self.assertIn("FX::Old", merged.warnings[0])

    def test_rename_adds_declared_as_with_compressed_ranges(self):
        releases = tuple((4, minor) for minor in range(6))
        merged = g.merge_releases(
            "FX",
            [
                enum(("Old", 0), ("LatestVersion", 0)),
                enum(("Old", 0), ("LatestVersion", 0)),
                enum(("Mid", 0), ("LatestVersion", 0)),
                enum(("Old", 0), ("LatestVersion", 0)),
                enum(("Old", 0), ("LatestVersion", 0)),
                enum(("New", 0), ("LatestVersion", 0)),
            ],
            releases,
            "LatestVersion",
        )
        self.assertEqual(
            merged.declared_as, {"New": [("Old", "4.0–4.1, 4.3–4.4"), ("Mid", "4.2")]}
        )
        self.assertEqual(
            g.declared_as_docs(merged, "New", "    "),
            [
                "    /// Declared as `Old` in 4.0–4.1, 4.3–4.4.",
                "    /// Declared as `Mid` in 4.2.",
            ],
        )

    def test_warning_names_the_newest_declaration_of_the_value(self):
        merged = merge(
            [
                enum(("Lost", 3), ("Old", 7), ("Gone", 8), ("LatestVersion", 8)),
                enum(("Lost", 3), ("Old", 7), ("Gone", 8), ("LatestVersion", 8)),
                enum(("New", 7), ("Other", 8), ("LatestVersion", 8)),
            ]
        )
        self.assertEqual(
            merged.warnings,
            [
                "FX::Lost = 3 is not declared in the newest release (renamed or removed)",
                "FX::Old = 7 is not declared in the newest release; 7 is New there",
                "FX::Gone = 8 is not declared in the newest release; 8 is Other there",
            ],
        )

    def test_decreasing_latest_is_an_error(self):
        with self.assertRaisesRegex(g.ExtractError, "decreases from 3 in 5.0 to 2 in 5.1"):
            merge(
                [
                    enum(("A", 3), ("LatestVersion", 3)),
                    enum(("A", 3), ("LatestVersion", 2)),
                    enum(("A", 3), ("LatestVersion", 3)),
                ]
            )

    def test_newest_release_must_declare_the_enum(self):
        with self.assertRaisesRegex(g.ExtractError, "not declared in the newest release 5.2"):
            merge([enum(("A", 0), ("LatestVersion", 0)), None, None])

    def test_sentinels_and_excluded_names_are_dropped(self):
        merged = merge(
            [
                enum(("EX_A", 0), ("EX_Max", 0x100)),
                enum(("EX_A", 0), ("EX_B", 1), ("EX_Max", 0xFF)),
                enum(("EX_A", 0), ("EX_B", 1), ("EX_Max", 0xFF)),
            ],
            latest_name=None,
            excluded=frozenset({"EX_Max"}),
        )
        self.assertEqual(merged.constants, [("EX_A", 0), ("EX_B", 1)])
        self.assertEqual(merged.latest_by_release, [])
        merged = merge(
            [enum(("A", 0), ("FooPlusOne", 1), ("BAR_PLUS_ONE", 1), ("LatestVersion", 0))] * 3
        )
        self.assertEqual(merged.constants, [("A", 0)])


class FileVersionExtractionTests(unittest.TestCase):
    config = g.Config(
        releases=((4, 27), (5, 0)),
        file_versions=(g.FileVersionEnum("ue5", "EV", "AUTOMATIC_VERSION"),),
        custom_versions=(),
        expr_token=g.DEFAULT_CONFIG.expr_token,
        object_version_header="H/ObjectVersion.h",
    )
    with_enum = "enum class EV : uint32 { INITIAL_VERSION = 1000, AUTOMATIC_VERSION = 1000 };"

    def tree(self, header, ref):
        return FakeTree({"H/ObjectVersion.h": header}, ref)

    def test_enum_missing_from_an_older_release_is_none(self):
        trees = [
            self.tree("enum class Other { A };", "origin/4.27"),
            self.tree(self.with_enum, "origin/5.0"),
        ]
        extracted = [g.extract_file_version_enums(tree, self.config) for tree in trees]
        self.assertIsNone(extracted[0]["ue5"])
        merged = g.merge_releases(
            "EV", [e["ue5"] for e in extracted], self.config.releases, "AUTOMATIC_VERSION"
        )
        self.assertEqual(merged.latest_by_release, [-1, 1000])
        self.assertEqual(merged.constants, [("INITIAL_VERSION", 1000)])

    def test_enum_missing_from_the_newest_release_is_an_error(self):
        extracted = [
            g.extract_file_version_enums(self.tree(self.with_enum, "origin/4.27"), self.config),
            g.extract_file_version_enums(self.tree("enum class Other { A };", "origin/5.0"), self.config),
        ]
        with self.assertRaisesRegex(g.ExtractError, "not declared in the newest release 5.0"):
            g.merge_releases(
                "EV", [e["ue5"] for e in extracted], self.config.releases, "AUTOMATIC_VERSION"
            )

    def test_renamed_object_version_enums_with_legacy_aliases(self):
        header = """
            enum EUnrealEngineObjectLegacyVersion { VER_UE4_AUTOMATIC_VERSION = 522 };
            using EUnrealEngineObjectUE4Version = EUnrealEngineObjectLegacyVersion;
            enum class EUnrealEngineObjectCurrentVersion : uint32 { AUTOMATIC_VERSION = 1018 };
            using EUnrealEngineObjectUE5Version = EUnrealEngineObjectCurrentVersion;
        """
        config = g.DEFAULT_CONFIG
        tree = FakeTree({config.object_version_header: header}, "origin/5.9")
        versions = g.extract_file_version_enums(tree, config)
        for spec, expected in zip(config.file_versions, (522, 1018)):
            self.assertEqual(versions[spec.module].value_of(spec.latest_name), expected)

    def test_malformed_enum_still_raises(self):
        config = g.DEFAULT_CONFIG
        header = """
            enum EUnrealEngineObjectUE4Version { A = 1 << 2 };
            enum EUnrealEngineObjectLegacyVersion { VER_UE4_AUTOMATIC_VERSION = 522 };
        """
        tree = FakeTree({config.object_version_header: header}, "origin/5.9")
        with self.assertRaisesRegex(g.ExtractError, "unsupported enumerator expression"):
            g.extract_file_version_enums(tree, config)

    def test_missing_header_still_raises(self):
        with self.assertRaisesRegex(g.ExtractError, "not found"):
            g.extract_file_version_enums(FakeTree({}, "origin/4.27"), self.config)


class RenderTests(unittest.TestCase):
    config = g.Config(
        releases=((5, 0), (5, 1)),
        file_versions=(g.FileVersionEnum("ue5", "EV", "AUTOMATIC_VERSION"),),
        custom_versions=("FX",),
        expr_token=g.ExprTokenEnum("EExprToken", "S.h", frozenset({"EX_Max"})),
    )

    def merged(self, constants, latest_by_release, latest_value):
        return g.MergedEnum(constants, latest_by_release, latest_value, [])

    def render(self, custom_constants=(("A", 0), ("B", 1))):
        return g.render_version_tables(
            self.config,
            {"ue5": self.merged([("INITIAL_VERSION", 1000)], [1000, 1001], 1001)},
            {
                "FX": (
                    (0x9C54D522, 0xA8264FBE, 0x94210746, 0x61B482D0),
                    self.merged(list(custom_constants), [-1, 1], 1),
                    "H/FX.h",
                )
            },
        )

    def test_guid_literal_format(self):
        self.assertEqual(
            g.rust_guid((0x9C54D522, 0xA8264FBE, 0x94210746, 0x61B482D0)),
            "Guid([0x9C54_D522, 0xA826_4FBE, 0x9421_0746, 0x61B4_82D0])",
        )
        self.assertEqual(g.rust_guid((1, 0, 0, 0)), "Guid([0x0000_0001, 0x0000_0000, 0x0000_0000, 0x0000_0000])")

    def test_version_tables(self):
        source = self.render()
        self.assertIn("// @generated by tools/ue_tables.py from Unreal Engine origin/5.0 .. origin/5.1.", source)
        self.assertIn("#![allow(dead_code, non_snake_case, non_upper_case_globals)]", source)
        self.assertIn("pub const RELEASES: [(u16, u16); 2] = [(5, 0), (5, 1)];", source)
        self.assertIn("pub mod ue5 {", source)
        self.assertIn("pub const LATEST_BY_RELEASE: [i32; 2] = [1000, 1001];", source)
        self.assertIn("pub const AUTOMATIC_VERSION: i32 = 1001;", source)
        self.assertIn("pub const INITIAL_VERSION: i32 = 1000;", source)
        self.assertIn("/// `FX` (H/FX.h).\npub mod FX {", source)
        self.assertIn("pub const GUID: Guid = Guid([0x9C54_D522", source)
        self.assertIn("pub const LATEST_BY_RELEASE: [i32; 2] = [-1, 1];", source)
        self.assertIn("pub const LatestVersion: i32 = 1;", source)
        self.assertIn("pub const B: i32 = 1;", source)

    def test_keyword_and_collision_are_errors(self):
        with self.assertRaisesRegex(g.ExtractError, "Rust keyword"):
            self.render(custom_constants=(("match", 0),))
        with self.assertRaisesRegex(g.ExtractError, "collides"):
            self.render(custom_constants=(("GUID", 0),))
        with self.assertRaisesRegex(g.ExtractError, "collides"):
            self.render(custom_constants=(("LATEST_BY_RELEASE", 0),))

    def test_expr_token_rendering(self):
        source = g.render_expr_tokens(
            self.config, self.merged([("EX_LocalVariable", 0), ("EX_Jump", 0x1C)], [], None)
        )
        self.assertIn("pub const EX_LocalVariable: u8 = 0x00;", source)
        self.assertIn("pub const EX_Jump: u8 = 0x1C;", source)
        self.assertIn('EX_Jump => Some("EX_Jump"),', source)
        self.assertIn("pub const fn name(token: u8) -> Option<&'static str> {", source)
        self.assertIn("_ => None,", source)
        self.assertIn("#![allow(dead_code, non_upper_case_globals)]", source)

    def test_expr_token_value_checks(self):
        with self.assertRaisesRegex(g.ExtractError, "does not fit in a u8"):
            g.render_expr_tokens(self.config, self.merged([("EX_A", 0x100)], [], None))
        with self.assertRaisesRegex(g.ExtractError, "share the value"):
            g.render_expr_tokens(self.config, self.merged([("EX_A", 1), ("EX_B", 1)], [], None))


def release_files(extra_enum, extra_custom, extra_tokens):
    return {
        "H/ObjectVersion.h": (
            "enum class EV : uint32 { INITIAL_VERSION = 1000, %s AUTOMATIC_VERSION_PLUS_ONE,"
            " AUTOMATIC_VERSION = AUTOMATIC_VERSION_PLUS_ONE - 1 };" % extra_enum
        ),
        "H/FX.h": (
            "struct CORE_API FX {\n"
            "  enum Type { Before = 0, %s VersionPlusOne, LatestVersion = VersionPlusOne - 1 };\n"
            "  static const FGuid GUID;\n};\n"
            "const FGuid FX::GUID(0x9C54D522, 0xA8264FBE, 0x94210746, 0x61B482D0);\n" % extra_custom
        ),
        "S/Script.h": "enum EExprToken : uint8 { EX_A = 0x00, %s EX_Max = 0x100 };" % extra_tokens,
    }


class EndToEndTests(unittest.TestCase):
    def test_render_over_a_fake_tree_with_two_releases(self):
        config = g.Config(
            releases=((5, 0), (5, 1)),
            file_versions=(g.FileVersionEnum("ue5", "EV", "AUTOMATIC_VERSION"),),
            custom_versions=("FX",),
            expr_token=g.ExprTokenEnum("EExprToken", "S/Script.h", frozenset({"EX_Max"})),
            object_version_header="H/ObjectVersion.h",
        )
        trees = [
            FakeTree(release_files("", "First,", "EX_B = 0x1C,"), "origin/5.0"),
            FakeTree(release_files("NEXT,", "First, Second,", "EX_B = 0x1C, EX_C,"), "origin/5.1"),
        ]
        version_source, token_source, warnings = g.extract_tables(trees, config)
        self.assertEqual(warnings, [])
        self.assertIn("pub const LATEST_BY_RELEASE: [i32; 2] = [1000, 1001];", version_source)
        self.assertIn("pub const AUTOMATIC_VERSION: i32 = 1001;", version_source)
        self.assertIn("pub const NEXT: i32 = 1001;", version_source)
        self.assertIn("/// `FX` (H/FX.h).", version_source)
        self.assertIn("pub const LATEST_BY_RELEASE: [i32; 2] = [1, 2];", version_source)
        self.assertIn("pub const LatestVersion: i32 = 2;", version_source)
        self.assertIn("pub const Second: i32 = 2;", version_source)
        self.assertIn("Guid([0x9C54_D522, 0xA826_4FBE, 0x9421_0746, 0x61B4_82D0])", version_source)
        self.assertIn("pub const EX_B: u8 = 0x1C;", token_source)
        self.assertIn("pub const EX_C: u8 = 0x1D;", token_source)
        self.assertNotIn("EX_Max", token_source)
        self.assertEqual(
            (version_source, token_source, warnings), g.extract_tables(trees, config)
        )


if __name__ == "__main__":
    unittest.main()
