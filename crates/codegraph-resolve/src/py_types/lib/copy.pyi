from typing import *

_T = TypeVar("_T")

# @param x: the value.
def copy(x: _T) -> _T: ...
# @param x: the value; @param memo: what was copied already; @param _nil: not for use.
def deepcopy(x: _T, memo: Any = None, _nil: Any = ...) -> _T: ...
# @param obj: the object; @param changes: the fields that change.
def replace(obj: _T, /, **changes: Any) -> _T: ...
