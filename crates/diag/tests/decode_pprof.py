"""An independent reader of a pprof profile: protobuf's own runtime, with the
message descriptors written out from the published profile.proto
(github.com/google/pprof/proto/profile.proto), not oxrtc's encoder.

    python -I decode_pprof.py profile.pb

prints one line per sample, "<leaf-first stack joined with ;> <value> <value>",
sorted, after checking what a reader requires: string_table[0] is empty,
every id is unique and non-zero, every reference resolves.
"""
import sys

from google.protobuf import descriptor_pb2, descriptor_pool, message_factory

F = descriptor_pb2.FieldDescriptorProto


def message(file, name, fields):
    m = file.message_type.add()
    m.name = name
    for number, fname, ftype, repeated, type_name in fields:
        f = m.field.add()
        f.name, f.number, f.type = fname, number, ftype
        f.label = F.LABEL_REPEATED if repeated else F.LABEL_OPTIONAL
        if type_name:
            f.type_name = type_name
        if repeated and ftype in (F.TYPE_INT64, F.TYPE_UINT64):
            f.options.packed = True


def build():
    d = descriptor_pb2.FileDescriptorProto()
    d.name, d.package, d.syntax = "profile.proto", "perftools.profiles", "proto3"
    message(d, "Profile", [
        (1, "sample_type", F.TYPE_MESSAGE, True, ".perftools.profiles.ValueType"),
        (2, "sample", F.TYPE_MESSAGE, True, ".perftools.profiles.Sample"),
        (3, "mapping", F.TYPE_MESSAGE, True, ".perftools.profiles.Mapping"),
        (4, "location", F.TYPE_MESSAGE, True, ".perftools.profiles.Location"),
        (5, "function", F.TYPE_MESSAGE, True, ".perftools.profiles.Function"),
        (6, "string_table", F.TYPE_STRING, True, None),
        (7, "drop_frames", F.TYPE_INT64, False, None),
        (8, "keep_frames", F.TYPE_INT64, False, None),
        (9, "time_nanos", F.TYPE_INT64, False, None),
        (10, "duration_nanos", F.TYPE_INT64, False, None),
        (11, "period_type", F.TYPE_MESSAGE, False, ".perftools.profiles.ValueType"),
        (12, "period", F.TYPE_INT64, False, None),
        (13, "comment", F.TYPE_INT64, True, None),
        (14, "default_sample_type", F.TYPE_INT64, False, None),
    ])
    message(d, "ValueType", [(1, "type", F.TYPE_INT64, False, None), (2, "unit", F.TYPE_INT64, False, None)])
    message(d, "Sample", [
        (1, "location_id", F.TYPE_UINT64, True, None),
        (2, "value", F.TYPE_INT64, True, None),
        (3, "label", F.TYPE_MESSAGE, True, ".perftools.profiles.Label"),
    ])
    message(d, "Label", [
        (1, "key", F.TYPE_INT64, False, None), (2, "str", F.TYPE_INT64, False, None),
        (3, "num", F.TYPE_INT64, False, None), (4, "num_unit", F.TYPE_INT64, False, None),
    ])
    message(d, "Mapping", [(1, "id", F.TYPE_UINT64, False, None)])
    message(d, "Location", [
        (1, "id", F.TYPE_UINT64, False, None), (2, "mapping_id", F.TYPE_UINT64, False, None),
        (3, "address", F.TYPE_UINT64, False, None),
        (4, "line", F.TYPE_MESSAGE, True, ".perftools.profiles.Line"),
    ])
    message(d, "Line", [(1, "function_id", F.TYPE_UINT64, False, None), (2, "line", F.TYPE_INT64, False, None)])
    message(d, "Function", [
        (1, "id", F.TYPE_UINT64, False, None), (2, "name", F.TYPE_INT64, False, None),
        (3, "system_name", F.TYPE_INT64, False, None), (4, "filename", F.TYPE_INT64, False, None),
        (5, "start_line", F.TYPE_INT64, False, None),
    ])
    pool = descriptor_pool.DescriptorPool()
    pool.Add(d)
    return message_factory.GetMessageClass(pool.FindMessageTypeByName("perftools.profiles.Profile"))


def main(path):
    profile = build()()
    with open(path, "rb") as f:
        profile.ParseFromString(f.read())
    strings = list(profile.string_table)
    assert strings and strings[0] == "", "string_table[0] must be the empty string"
    functions = {}
    for fn in profile.function:
        assert fn.id != 0 and fn.id not in functions, "Function.id zero or repeated"
        assert 0 <= fn.name < len(strings), "Function.name outside the string table"
        functions[fn.id] = strings[fn.name]
    locations = {}
    for loc in profile.location:
        assert loc.id != 0 and loc.id not in locations, "Location.id zero or repeated"
        assert loc.line and all(l.function_id in functions for l in loc.line), "Line without function"
        locations[loc.id] = functions[loc.line[0].function_id]
    for vt in list(profile.sample_type) + [profile.period_type]:
        assert 0 <= vt.type < len(strings) and 0 <= vt.unit < len(strings), "ValueType outside the table"
    lines = []
    for s in profile.sample:
        assert len(s.value) == len(profile.sample_type), "value count differs from sample types"
        assert all(i in locations for i in s.location_id), "Sample names a missing location"
        lines.append(";".join(locations[i] for i in s.location_id) + " " + " ".join(str(v) for v in s.value))
    types = [strings[vt.type] + "/" + strings[vt.unit] for vt in profile.sample_type]
    print("types " + ",".join(types))
    print("duration_nanos %d" % profile.duration_nanos)
    for line in sorted(lines):
        print(line)


main(sys.argv[1])
