from typing import *

_E = TypeVar("_E")

class ExceptionInfo(Generic[_E]):
    @property
    def type(self) -> Type[_E]: ...
    @property
    def value(self) -> _E: ...

class RaisesExc(ContextManager[ExceptionInfo[_E]]): ...

@overload
# @param expected_exception: the exception, or several; @param func: the function; @param args: the arguments; @param kwargs: arguments by name.
def raises(expected_exception: Type[_E] | Tuple[Type[_E], ...], func: Callable[..., Any], *args: Any, **kwargs: Any) -> ExceptionInfo[_E]: ...
@overload
# @param expected_exception: the exception, or several; @param match: what the message has to match; @param check: a test of the exception.
def raises(expected_exception: Type[_E] | Tuple[Type[_E], ...], *, match: Any = None, check: Any = None) -> RaisesExc[_E]: ...
