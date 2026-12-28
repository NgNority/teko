"""Writes the two made-up models that the tagger tests run. Needs `onnx`.

Each takes a picture of 4 by 4 and gives, for red, green and blue, its average
times 8 less 4, so that a full colour scores near 1 after a sigmoid and none of
it near 0. Then come two ratings that never change. `tiny.onnx` takes a colour
at a time, and `tiny-rows.onnx` takes its colours together, row by row.
"""

from pathlib import Path

from onnx import TensorProto, checker, helper, save


def model(shape, axes):
    def number(name, values):
        return helper.make_tensor(name, TensorProto.FLOAT, [len(values)], values)

    nodes = [
        helper.make_node("ReduceMean", ["input"], ["mean"], axes=axes, keepdims=0),
        helper.make_node("Mul", ["mean", "eight"], ["scaled"]),
        helper.make_node("Sub", ["scaled", "four"], ["colours"]),
        helper.make_node("Concat", ["colours", "ratings"], ["output"], axis=1),
    ]
    graph = helper.make_graph(
        nodes,
        "tiny",
        [helper.make_tensor_value_info("input", TensorProto.FLOAT, shape)],
        [helper.make_tensor_value_info("output", TensorProto.FLOAT, [1, 5])],
        [
            number("eight", [8.0]),
            number("four", [4.0]),
            helper.make_tensor("ratings", TensorProto.FLOAT, [1, 2], [-1.0, 2.0]),
        ],
    )
    made = helper.make_model(graph, opset_imports=[helper.make_opsetid("", 17)])
    made.ir_version = 8
    checker.check_model(made)
    return made


here = Path(__file__).parent
save(model([1, 3, 4, 4], [2, 3]), here / "tiny.onnx")
save(model([1, 4, 4, 3], [1, 2]), here / "tiny-rows.onnx")
